//! What the rules of the window make of the names of its items, and whether the items can have the new
//! ones: worked out by a worker ([`plan`]), which looks at the folders of the items once
//! ([`Look::at`]).

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::time::SystemTime;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rf_core::{Entry, Facts, Moment, Os, VPath};
use rf_jobs::preflight::{FsKind, check_name, check_path_len};
use rf_jobs::{IssueKind, NewName};
use rf_rename::{Item, Outcome, Problem, Rule, Rules};
use rf_vfs::{CancelToken, NameFolding, Vfs, fold_name};

use crate::facts::{Known, tells};
use crate::pane::{Paths, Row};

/// The items a window is about, in the order of the list they were chosen in.
pub struct Chosen {
    pub rows: Vec<Row>,
    pub paths: Paths,
}

/// One list of items is the same as itself alone, so that a window is soon compared with what it was.
impl PartialEq for Chosen {
    fn eq(&self, other: &Chosen) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for Chosen {}

/// The names of the user's files stay out of what is written for a developer.
impl fmt::Debug for Chosen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chosen")
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

/// The name of the item of `row`, without the folders that a row of a list of many has in it.
pub fn own_name(row: &Entry) -> &OsStr {
    let whole = std::path::Path::new(&row.name);
    whole.file_name().unwrap_or(&row.name)
}

/// What there is to know of the items and their folders before any rule.
pub struct Look {
    items: Vec<Placed>,
    folders: Vec<Folder>,
}

/// Where an item is, and its times as this computer writes them.
struct Placed {
    path: Option<VPath>,
    /// Its place in [`Look::folders`].
    folder: usize,
    modified: Option<Moment>,
    created: Option<Moment>,
}

struct Folder {
    path: VPath,
    name: String,
    fs: FsKind,
    folding: NameFolding,
    /// The names of what is there besides the items of the window, as the folder compares names.
    others: HashSet<String>,
}

impl Look {
    /// Looks at the folders of the items `chosen` through `vfs`, for the time zone `zone`. A folder
    /// that cannot be listed has nothing else in it as far as is known: the job finds what is.
    pub fn at(chosen: &Chosen, vfs: &Vfs, zone: &TimeZone, cancel: &CancelToken) -> Look {
        let mut places: HashMap<VPath, usize> = HashMap::new();
        let mut folders: Vec<Folder> = Vec::new();
        let mut own: Vec<HashSet<OsString>> = Vec::new();
        let mut items = Vec::with_capacity(chosen.rows.len());
        for row in &chosen.rows {
            let path = chosen.paths.of(row);
            let parent = path.as_ref().and_then(VPath::parent);
            let folder = match parent {
                Some(parent) => *places.entry(parent.clone()).or_insert_with(|| {
                    folders.push(Folder::new(parent));
                    own.push(HashSet::new());
                    folders.len() - 1
                }),
                // Nothing gives such an item a name.
                None => usize::MAX,
            };
            if let (Some(own), Some(name)) = (
                own.get_mut(folder),
                path.as_ref().and_then(VPath::file_name),
            ) {
                own.insert(name.to_owned());
            }
            items.push(Placed {
                path,
                folder,
                modified: row.modified.and_then(|at| moment(at, zone)),
                created: row.created.and_then(|at| moment(at, zone)),
            });
        }
        for (folder, own) in folders.iter_mut().zip(&own) {
            if cancel.is_cancelled() {
                break;
            }
            folder.look(own, vfs, cancel);
        }
        Look { items, folders }
    }

    /// The new names that `rows` tell of, for the job that gives them.
    fn names(&self, rows: &[RowPlan]) -> Vec<NewName> {
        let given = self.items.iter().zip(rows);
        given
            .filter_map(|(item, row)| match (&item.path, &row.outcome) {
                (Some(path), Outcome::New(name)) => Some(NewName {
                    path: path.clone(),
                    name: name.clone(),
                }),
                _ => None,
            })
            .collect()
    }
}

impl fmt::Debug for Look {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Look")
            .field("items", &self.items.len())
            .field("folders", &self.folders.len())
            .finish()
    }
}

impl Folder {
    fn new(path: VPath) -> Folder {
        Folder {
            name: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            path,
            fs: FsKind::Other,
            folding: NameFolding::of(Os::CURRENT),
            others: HashSet::new(),
        }
    }

    /// Finds how the folder's disk takes names, and what is in it besides the items called `own`.
    fn look(&mut self, own: &HashSet<OsString>, vfs: &Vfs, cancel: &CancelToken) {
        let Ok(provider) = vfs.provider(&self.path) else {
            return;
        };
        self.fs = FsKind::from_fs_name(provider.fs_name(&self.path).as_deref());
        self.folding = self.fs.folding();
        let listed = provider.list(&self.path, cancel, &mut |entries: Vec<Entry>| {
            let others = entries.iter().filter(|entry| !own.contains(&entry.name));
            let folded = others.map(|entry| fold_name(&entry.name, self.folding));
            self.others.extend(folded);
        });
        // What came before an error is there all the same.
        drop(listed);
    }
}

/// `at` as a clock on the wall says it in `zone`.
fn moment(at: SystemTime, zone: &TimeZone) -> Option<Moment> {
    let at = Timestamp::try_from(at).ok()?.to_zoned(zone.clone());
    Some(Moment {
        year: u16::try_from(at.year()).ok()?,
        month: at.month().unsigned_abs(),
        day: at.day().unsigned_abs(),
        hour: at.hour().unsigned_abs(),
        minute: at.minute().unsigned_abs(),
        second: at.second().unsigned_abs(),
    })
}

/// Why an item cannot have its new name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing is left of the name.
    Empty,
    /// It is `.` or `..`.
    Dots,
    /// Another item gets the same one.
    Twice,
    /// Something in the folder has it, and keeps it.
    Taken,
    /// The disk takes no such name.
    Bad(IssueKind),
}

/// What becomes of one item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowPlan {
    pub outcome: Outcome,
    pub trouble: Option<Trouble>,
}

/// How many items there are of each sort.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// They get another name.
    pub changes: usize,
    /// They keep theirs, as the rules leave it.
    pub same: usize,
    /// They keep theirs, as there is no value for a variable, or it is no text.
    pub lacks: usize,
    /// Their files are not read yet.
    pub reading: usize,
    /// Of those that get another name, the ones that cannot have it.
    pub troubles: usize,
}

/// What becomes of all the items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub rows: Vec<RowPlan>,
    pub counts: Counts,
    /// What the job is to do, once nothing is in the way of any item and every file is read.
    pub names: Vec<NewName>,
}

impl Preview {
    /// The place of the first item after `at` that cannot have its new name, from the top again after
    /// the last one.
    pub fn next_trouble(&self, at: Option<usize>) -> Option<usize> {
        let in_trouble = |row: &usize| {
            let row = self.rows.get(*row);
            row.is_some_and(|row| row.trouble.is_some())
        };
        let after = at.map_or(0, |at| at + 1);
        (after..self.rows.len()).chain(0..after).find(in_trouble)
    }
}

/// What the worker found of the rules number `number` of the window `id`.
#[derive(Clone, Debug)]
pub struct Planned {
    pub id: u64,
    pub number: u64,
    /// The rules that cannot be followed, by their places, if any cannot.
    pub found: Result<Preview, Vec<(usize, Problem)>>,
}

/// What `rules` make of the items `chosen`, of which `look` and `known` tell; `None` when `stop` said so.
pub fn plan(
    rules: &[Rule],
    chosen: &Chosen,
    look: &Look,
    known: &Known,
    stop: impl Fn() -> bool,
) -> Option<Result<Preview, Vec<(usize, Problem)>>> {
    let rules = match Rules::new(rules) {
        Ok(rules) => rules,
        Err(problems) => return Some(Err(problems)),
    };
    let nothing = Facts::default();
    let facts: Vec<_> = if rules.reads_files() {
        let of = |row: &Row| tells(row).then(|| known.of(row));
        chosen.rows.iter().map(of).collect()
    } else {
        Vec::new()
    };
    let items = chosen.rows.iter().zip(&look.items).enumerate();
    let items = items.map(|(at, (row, placed))| Item {
        name: own_name(row),
        is_dir: row.kind == rf_core::EntryKind::Dir,
        folder: placed.folder,
        parent: look
            .folders
            .get(placed.folder)
            .map_or("", |folder| &folder.name),
        modified: placed.modified,
        created: placed.created,
        facts: match facts.get(at) {
            // Its file has something to say, once it is read.
            Some(Some(known)) => known.as_deref(),
            _ => Some(&nothing),
        },
    });
    let outcomes = rules.apply(items, &stop);
    if outcomes.len() < chosen.rows.len() || stop() {
        return None;
    }
    Some(Ok(judged(outcomes, chosen, look)))
}

/// Which name an item of a folder ends with, as the folder compares names.
type Final = (usize, String);

/// `outcomes` of the items `chosen`, with what is in the way of each.
fn judged(outcomes: Vec<Outcome>, chosen: &Chosen, look: &Look) -> Preview {
    let last = |at: usize, name: &OsStr| -> Option<Final> {
        let folder = look.items[at].folder;
        let folding = look.folders.get(folder)?.folding;
        Some((folder, fold_name(name, folding)))
    };
    // How many items come to each name, and whether one of the window has it and keeps it.
    let mut ends: HashMap<Final, (usize, bool)> = HashMap::with_capacity(outcomes.len());
    for (at, outcome) in outcomes.iter().enumerate() {
        let (name, comes) = match outcome {
            Outcome::New(new) => (OsStr::new(new), true),
            _ => (own_name(&chosen.rows[at]), false),
        };
        if let Some(last) = last(at, name) {
            let end = ends.entry(last).or_default();
            end.0 += usize::from(comes);
            end.1 |= !comes;
        }
    }
    let mut counts = Counts::default();
    let rows = outcomes.into_iter().enumerate().map(|(at, outcome)| {
        let trouble = match &outcome {
            Outcome::New(name) => {
                counts.changes += 1;
                let last = last(at, OsStr::new(name));
                in_the_way(name, look.folders.get(look.items[at].folder), || {
                    let last = last?;
                    let folder = &look.folders[last.0];
                    let (count, keeps) = ends.get(&last).copied().unwrap_or_default();
                    if keeps || folder.others.contains(&last.1) {
                        Some(Trouble::Taken)
                    } else {
                        (count > 1).then_some(Trouble::Twice)
                    }
                })
            }
            Outcome::TooLong => {
                counts.changes += 1;
                Some(Trouble::Bad(IssueKind::NameTooLong { len: 0, max: 255 }))
            }
            Outcome::Same => {
                counts.same += 1;
                None
            }
            Outcome::Lacks(_) | Outcome::NotText => {
                counts.lacks += 1;
                None
            }
            Outcome::Reading => {
                counts.reading += 1;
                None
            }
        };
        counts.troubles += usize::from(trouble.is_some());
        RowPlan { outcome, trouble }
    });
    let rows: Vec<RowPlan> = rows.collect();
    let names = if counts.troubles == 0 && counts.reading == 0 {
        look.names(&rows)
    } else {
        Vec::new()
    };
    Preview {
        rows,
        counts,
        names,
    }
}

/// What is in the way of an item of `folder` that is to be called `name`, where `clash` says whether
/// another has that name.
fn in_the_way(
    name: &str,
    folder: Option<&Folder>,
    clash: impl FnOnce() -> Option<Trouble>,
) -> Option<Trouble> {
    if name.trim().is_empty() {
        return Some(Trouble::Empty);
    }
    if name == "." || name == ".." {
        return Some(Trouble::Dots);
    }
    // What no name on this system has in it, whatever the disk is.
    let divides = |c: char| c == '\0' || c == '/' || (cfg!(windows) && "\\:".contains(c));
    if let Some(sign) = name.chars().find(|c| divides(*c)) {
        return Some(Trouble::Bad(IssueKind::InvalidCharacter(sign)));
    }
    let folder = folder?;
    if let Some(issue) = check_name(OsStr::new(name), folder.fs).into_iter().next() {
        return Some(Trouble::Bad(issue));
    }
    let there = folder.path.join(name).ok()?;
    match check_path_len(&there, Os::CURRENT) {
        Some(issue) => Some(Trouble::Bad(issue)),
        None => clash(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rf_core::EntryKind;
    use rf_rename::{Act, Letters, Part, Variable};

    use super::*;
    use crate::facts::{Stamp, Told};

    /// The items `names` of the folder `folder`, of which those that end in `/` are folders.
    fn chosen(folder: &Path, names: &[&str]) -> Chosen {
        let row = |name: &&str| match name.strip_suffix('/') {
            Some(name) => Row::new(Entry::new(name, EntryKind::Dir)),
            None => Row::new(Entry::new(name, EntryKind::File)),
        };
        Chosen {
            rows: names.iter().map(row).collect(),
            paths: Paths::in_folder(VPath::local(folder).expect("a local path")),
        }
    }

    /// A folder with the files `names`.
    fn folder_of(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a folder");
        for name in names {
            std::fs::write(dir.path().join(name), "x").expect("a file");
        }
        dir
    }

    fn look(chosen: &Chosen) -> Look {
        Look::at(
            chosen,
            &Vfs::with_local(),
            &TimeZone::UTC,
            &CancelToken::new(),
        )
    }

    fn found(rules: &[Rule], chosen: &Chosen, known: &Known) -> Preview {
        let found = plan(rules, chosen, &look(chosen), known, || false);
        found.expect("nobody stopped it").expect("rules")
    }

    fn named(text: &str) -> Rule {
        Rule::new(Act::Name {
            text: text.to_owned(),
        })
    }

    /// Every `find` of a whole name, as an expression, becomes `with`.
    fn replaced(find: &str, with: &str) -> Rule {
        Rule::new(Act::Replace {
            find: find.to_owned(),
            with: with.to_owned(),
            regex: true,
            match_case: true,
            first_only: false,
            part: Part::Whole,
        })
    }

    fn troubles(preview: &Preview) -> Vec<Option<Trouble>> {
        let rows = preview.rows.iter();
        rows.map(|row| row.trouble.clone()).collect()
    }

    #[test]
    fn a_name_that_something_keeps_is_taken() {
        let dir = folder_of(&["a.txt", "b.txt", "c.txt"]);
        let chosen = chosen(dir.path(), &["a.txt", "b.txt"]);
        // `b.txt` is in the window and stays, `c.txt` is only in the folder.
        for (find, with) in [("^a", "b"), ("^a", "c"), ("^b", "c")] {
            let preview = found(&[replaced(find, with)], &chosen, &Known::default());
            let expected = if find == "^a" {
                [Some(Trouble::Taken), None]
            } else {
                [None, Some(Trouble::Taken)]
            };
            assert_eq!(troubles(&preview), expected, "{find} {with}");
            assert_eq!(preview.counts.troubles, 1);
            assert_eq!(preview.names, [], "no job is made of it");
        }
        // One that goes away itself leaves its name.
        let preview = found(
            &[replaced("^b", "d"), replaced("^a", "b")],
            &chosen,
            &Known::default(),
        );
        assert_eq!(troubles(&preview), [None, None]);
    }

    #[test]
    fn two_items_change_names_with_each_other() {
        let dir = folder_of(&["a.txt", "b.txt"]);
        let chosen = chosen(dir.path(), &["a.txt", "b.txt"]);
        let rules = [
            replaced("^a", "c"),
            replaced("^b", "a"),
            replaced("^c", "b"),
        ];
        let preview = found(&rules, &chosen, &Known::default());
        assert_eq!(troubles(&preview), [None, None]);
        let names: Vec<(Option<&OsStr>, &str)> = preview
            .names
            .iter()
            .map(|new| (new.path.file_name(), new.name.as_str()))
            .collect();
        let pair = |old: &'static str, new: &'static str| (Some(OsStr::new(old)), new);
        assert_eq!(names, [pair("a.txt", "b.txt"), pair("b.txt", "a.txt")]);
    }

    #[test]
    fn one_name_for_two_items_is_in_the_way_of_both() {
        let dir = folder_of(&["a.txt", "b.txt", "c.pdf"]);
        let chosen = chosen(dir.path(), &["a.txt", "b.txt", "c.pdf"]);
        let preview = found(&[named("한 이름")], &chosen, &Known::default());
        let twice = Some(Trouble::Twice);
        assert_eq!(troubles(&preview), [twice.clone(), twice, None]);
        let counts = Counts {
            changes: 3,
            troubles: 2,
            ..Counts::default()
        };
        assert_eq!(preview.counts, counts);
        // From the top, then the next, then round again.
        assert_eq!(preview.next_trouble(None), Some(0));
        assert_eq!(preview.next_trouble(Some(0)), Some(1));
        assert_eq!(preview.next_trouble(Some(1)), Some(0));
    }

    /// Names that differ in case only are one name on some disks: an item's own is in nobody's way
    /// there, and those of two items are one where the disk says so.
    #[test]
    fn case_counts_as_the_disk_of_the_folder_says() {
        let dir = folder_of(&["a.txt", "b.txt"]);
        let two = chosen(dir.path(), &["a.txt", "b.txt"]);
        let upper = Rule::new(Act::Case {
            to: Letters::Upper,
            part: Part::Whole,
        });
        let preview = found(&[upper], &two, &Known::default());
        assert_eq!(troubles(&preview), [None, None]);

        let folding = look(&two).folders[0].folding;
        let preview = found(&[replaced("^b", "A")], &two, &Known::default());
        let expected = folding.ignores_case().then_some(Trouble::Taken);
        assert_eq!(troubles(&preview), [None, expected]);
    }

    #[test]
    fn names_that_no_folder_takes_say_why() {
        let dir = folder_of(&["a", "b"]);
        let chosen = chosen(dir.path(), &["a", "b/"]);
        let long = "가".repeat(200);
        let cases = [
            (replaced(".*", ""), Trouble::Empty),
            (replaced(".*", ".."), Trouble::Dots),
            (
                replaced(".*", "x/y"),
                Trouble::Bad(IssueKind::InvalidCharacter('/')),
            ),
        ];
        for (rule, trouble) in cases {
            let preview = found(std::slice::from_ref(&rule), &chosen, &Known::default());
            assert_eq!(preview.rows[0].trouble, Some(trouble), "{rule:?}");
        }
        // 600 bytes, or 200 units on Windows: each disk counts in its own way.
        let preview = found(&[replaced("^a$", &long)], &chosen, &Known::default());
        let limited = !matches!(look(&chosen).folders[0].fs, FsKind::Other);
        if limited && !cfg!(any(windows, target_os = "macos")) {
            let trouble = &preview.rows[0].trouble;
            assert!(
                matches!(trouble, Some(Trouble::Bad(IssueKind::NameTooLong { .. }))),
                "{trouble:?}"
            );
        }
    }

    #[test]
    fn a_value_of_a_file_is_waited_for_and_one_that_is_not_there_leaves_the_name() {
        let dir = folder_of(&["a.jpg", "b.jpg", "c.txt"]);
        let chosen = chosen(dir.path(), &["a.jpg", "b.jpg", "c.txt"]);
        let rules = [named("{taken:yyyy}")];
        let known = Known::default();
        let lacks = Outcome::Lacks(Variable::Taken);
        let outcomes = |preview: Preview| -> Vec<Outcome> {
            let rows = preview.rows.into_iter();
            rows.map(|row| row.outcome).collect()
        };
        let preview = found(&rules, &chosen, &known);
        assert_eq!((preview.counts.reading, preview.counts.lacks), (2, 1));
        assert_eq!(
            outcomes(preview),
            [Outcome::Reading, Outcome::Reading, lacks.clone()]
        );

        let told = |at: usize, facts: Facts| Told {
            name: chosen.rows[at].name.clone(),
            stamp: Stamp::of(&chosen.rows[at]),
            facts: std::sync::Arc::new(facts),
        };
        let taken = Moment {
            year: 2024,
            month: 5,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };
        let photo = Facts {
            taken: Some(taken),
            ..Facts::default()
        };
        known.learn([told(0, photo), told(1, Facts::default())]);
        let preview = found(&rules, &chosen, &known);
        assert_eq!(preview.names.len(), 1, "the others keep their names");
        let new = Outcome::New("2024.jpg".to_owned());
        assert_eq!(outcomes(preview), [new, lacks.clone(), lacks]);
    }

    #[test]
    fn the_times_of_an_item_are_those_of_the_clock_here() {
        let dir = folder_of(&["a"]);
        let mut entry = Entry::new("a", EntryKind::File);
        // 23:30 of the last day of a year at Greenwich.
        entry.modified = Some(SystemTime::UNIX_EPOCH + std::time::Duration::from_mins(28_928_130));
        let chosen = Chosen {
            rows: vec![Row::new(entry)],
            paths: Paths::in_folder(VPath::local(dir.path()).expect("a local path")),
        };
        for (zone, name) in [(0, "2024-12-31 2330"), (9, "2025-01-01 0830")] {
            let zone = TimeZone::fixed(jiff::tz::offset(zone));
            let look = Look::at(&chosen, &Vfs::with_local(), &zone, &CancelToken::new());
            let rules = [named("{modified:yyyy-MM-dd HHmm}")];
            let found = plan(&rules, &chosen, &look, &Known::default(), || false);
            let preview = found.expect("an answer").expect("rules");
            assert_eq!(preview.rows[0].outcome, Outcome::New(name.to_owned()));
        }
    }

    #[test]
    fn rules_that_cannot_be_followed_say_which_and_work_that_is_stopped_nothing() {
        let dir = folder_of(&["a"]);
        let chosen = chosen(dir.path(), &["a"]);
        let look = look(&chosen);
        let known = Known::default();
        let rules = [named("b"), replaced("(", "")];
        let found = plan(&rules, &chosen, &look, &known, || false);
        let problems = found.expect("an answer").expect_err("one is wrong");
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].0, 1);
        assert!(plan(&[named("b")], &chosen, &look, &known, || true).is_none());
        let shown = format!("{chosen:?} {look:?}");
        assert!(
            !shown.contains("a.txt") && shown.contains("Look"),
            "{shown}"
        );
    }

    /// The folder of the items cannot be listed: nothing more is known than the window has.
    #[test]
    fn a_folder_that_is_gone_is_in_nobody_s_way() {
        let dir = folder_of(&[]);
        let gone = dir.path().join("없음");
        let chosen = chosen(&gone, &["a", "b"]);
        let preview = found(&[replaced("^a$", "c")], &chosen, &Known::default());
        assert_eq!(troubles(&preview), [None, None]);
        assert_eq!(preview.names.len(), 1);
    }
}
