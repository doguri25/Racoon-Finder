//! One task: what is asked for, and who makes it of which kind of file.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};

use rf_preview::guarded;
use rf_vfs::CancelToken;

use crate::{
    Kind, Made, NotMade, Order, Password, Progress, Results, What, document, media, paper, pdf,
    picture, table,
};

/// The longest name of a file: in the units of Windows there, and in bytes elsewhere.
const LONGEST_NAME: usize = 255;
/// How many names are tried for a file whose own is taken.
const TRIES: u32 = 10_000;

/// One file to be made, or a folder of them: of one source, or of all of them.
pub(crate) struct Work<'a> {
    pub what: &'a What,
    pub kind: Kind,
    /// Their places. There is one at least.
    pub sources: &'a [PathBuf],
    /// See [`Order::passwords`].
    pub passwords: &'a [Password],
    /// The empty folder that is this work's own.
    pub into: &'a Path,
    /// Tells which share of this is done, from 0 to 1.
    pub tell: &'a mut dyn FnMut(f32),
    pub cancel: &'a CancelToken,
}

impl Work<'_> {
    pub fn source(&self) -> &Path {
        &self.sources[0]
    }

    /// The name of the first source without its extension, followed by `end` (`.pdf`, `_암호.pdf`): a
    /// long one is cut, so that a disk takes it.
    pub fn named(&self, end: &str) -> OsString {
        let stem = self.source().file_stem().unwrap_or(OsStr::new("_"));
        let with_end = |stem: &OsStr| {
            let mut name = stem.to_owned();
            name.push(end);
            name
        };
        let mut name = with_end(stem);
        let mut stem = stem.to_string_lossy().into_owned();
        while length_of(&name) > LONGEST_NAME && stem.pop().is_some() {
            name = with_end(stem.trim_end().as_ref());
        }
        name
    }

    /// A free place in the folder of this task for a file that is to be called `name`.
    pub fn place(&self, name: &OsStr) -> PathBuf {
        let place = self.into.join(name);
        let is_free = |place: &Path| fs::symlink_metadata(place).is_err();
        if is_free(&place) {
            return place;
        }
        let whole = Path::new(name);
        let numbered = |number: u32| {
            let mut name = whole.file_stem().unwrap_or(name).to_owned();
            name.push(format!(" ({number})"));
            if let Some(extension) = whole.extension() {
                name.push(".");
                name.push(extension);
            }
            self.into.join(name)
        };
        (2..TRIES)
            .map(numbered)
            .find(|place| is_free(place))
            .unwrap_or(place)
    }
}

/// How long `name` is, as the disks of this system count.
fn length_of(name: &OsStr) -> usize {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt as _;
        name.encode_wide().count()
    }
    #[cfg(not(windows))]
    name.len()
}

/// What `open` gives with no password, or with the first of `passwords` that it takes.
pub(crate) fn opened<'a, T>(
    passwords: &'a [Password],
    mut open: impl FnMut(Option<&'a Password>) -> Result<T, NotMade>,
) -> Result<T, NotMade> {
    let mut opened = open(None);
    for password in passwords {
        if !matches!(opened, Err(NotMade::Password)) {
            break;
        }
        opened = open(Some(password));
    }
    opened
}

/// All that is asked for, and the empty folder where it is made.
#[derive(Clone, Copy)]
pub(crate) struct Task<'a> {
    pub order: Order<'a>,
    pub into: &'a Path,
}

/// What came of one work: of each of its sources, in their order.
pub(crate) type Came = Vec<Result<Vec<Made>, NotMade>>;

impl<'a> Task<'a> {
    pub fn new(order: &Order<'a>, into: &'a Path) -> Task<'a> {
        let order = *order;
        Task { order, into }
    }

    /// The works this takes, each with the places of its sources among all: one for each source, or one
    /// for all of them.
    pub fn works(self) -> Vec<Vec<usize>> {
        let all = 0..self.order.sources.len();
        if self.order.together && !all.is_empty() {
            vec![all.collect()]
        } else {
            all.map(|index| vec![index]).collect()
        }
    }

    /// The folder that is the own one of the work at `at`: two sources of one name do not meet then,
    /// and what a failed one left goes with its folder.
    pub fn folder(self, at: usize) -> PathBuf {
        self.into.join(at.to_string())
    }

    /// Whether `came` is what the work at `at` could have made: files in its own folder, called by one
    /// name each. What makes them reads what nobody vouches for.
    pub fn is_sound(self, at: usize, came: &Came) -> bool {
        let folder = self.folder(at);
        let is_name = |name: &OsStr| {
            let mut parts = Path::new(name).components();
            matches!((parts.next(), parts.next()), (Some(Component::Normal(only)), None) if only == name)
        };
        let is_inside = |path: &Path| {
            let within = path.strip_prefix(&folder);
            within.is_ok_and(|rest| {
                let mut parts = rest.components();
                parts.clone().next().is_some()
                    && parts.all(|part| matches!(part, Component::Normal(_)))
            })
        };
        let made = came.iter().flatten().flatten();
        made.into_iter()
            .all(|made| is_name(&made.name) && is_inside(&made.path))
    }

    /// Removes what the work at `at` left.
    pub fn clear(self, at: usize) {
        // When it was never made, or the disk is gone, nothing is to be done.
        let _ = fs::remove_dir_all(self.folder(at));
    }
}

/// What came of a work of `count` sources that made nothing, for the reason `why`, which the one at `at`
/// among them gave.
pub(crate) fn failed(count: usize, at: usize, why: NotMade) -> Came {
    let mut came: Came = vec![Ok(Vec::new()); count];
    if let Some(blamed) = came.get_mut(at) {
        *blamed = Err(why);
    }
    came
}

pub(crate) fn kind_of(source: &Path) -> Option<Kind> {
    source.file_name().and_then(Kind::of_name)
}

/// See [`convert`](crate::convert).
pub(crate) fn all(task: Task<'_>, tell: &mut dyn FnMut(Progress), cancel: &CancelToken) -> Results {
    let mut results: Results = vec![Err(NotMade::Cancelled); task.order.sources.len()];
    let works = task.works();
    let mut done = |at: usize, came: Came| put(&mut results, &works[at], came);
    each(task, 0, tell, &mut done, cancel);
    results
}

/// Puts what `came` of the sources at the places `work` where it belongs.
pub(crate) fn put(results: &mut Results, work: &[usize], came: Came) {
    for (source, came) in work.iter().zip(came) {
        if let Some(result) = results.get_mut(*source) {
            *result = came;
        }
    }
}

/// Does the works of `task` from the one at `first` on, until `cancel` stops it, and gives what came of
/// each to `done`. One that fails does not stop the others.
pub(crate) fn each(
    task: Task<'_>,
    first: usize,
    tell: &mut dyn FnMut(Progress),
    done: &mut dyn FnMut(usize, Came),
    cancel: &CancelToken,
) {
    let works = task.works();
    let all = share(task.order.sources.len(), 1);
    let mut before: usize = works.iter().take(first).map(Vec::len).sum();
    for (at, work) in works.iter().enumerate().skip(first) {
        // It only goes forward, whatever is told, and so does the source that is at work.
        let mut furthest = 0.0_f32;
        let mut tell = |part: f32| {
            furthest = furthest.max(part).min(1.0);
            let within = furthest * share(work.len(), 1);
            tell(Progress {
                source: work[index(within, work.len())],
                done: ((share(before, 1) + within) / all).min(1.0),
            });
        };
        tell(0.0);
        if cancel.is_cancelled() {
            return;
        }
        let came = one(task, at, work, &mut tell, cancel);
        let failed = came.iter().any(Result::is_err);
        if failed {
            task.clear(at);
            if cancel.is_cancelled() {
                return;
            }
        } else {
            tell(1.0);
        }
        done(at, came);
        before += work.len();
    }
}

/// What is told when there is nothing new to tell but that it is still at work.
pub(crate) const STILL: f32 = 0.0;

/// `part` of `all`.
#[allow(clippy::cast_precision_loss, reason = "a progress needs no last digit")]
pub(crate) fn share(part: usize, all: usize) -> f32 {
    part as f32 / all.max(1) as f32
}

/// The share of `all` sources that is done when `part` of the one at `at` is.
pub(crate) fn within(at: usize, part: f32, all: usize) -> f32 {
    // The next one is not at work yet, however little is missing ([`index`]).
    (share(at, 1) + part * 0.9) / share(all, 1)
}

/// Which of `count` sources is at work when `done` of them are.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "it is no less than 0, and no more than there are"
)]
fn index(done: f32, count: usize) -> usize {
    // A third of a third is a little less than one.
    const NEARLY: f32 = 0.001;
    ((done + NEARLY) as usize).min(count - 1)
}

/// Does the work at `at`, of the sources at the places `work`.
fn one(
    task: Task<'_>,
    at: usize,
    work: &[usize],
    tell: &mut dyn FnMut(f32),
    cancel: &CancelToken,
) -> Came {
    let order = task.order;
    let sources: Vec<PathBuf> = work.iter().map(|at| order.sources[*at].clone()).collect();
    for (at, source) in sources.iter().enumerate() {
        if let Err(why) = is_file(source) {
            return failed(work.len(), at, why);
        }
        let can = kind_of(source).is_some_and(|kind| match order.what {
            What::Merged => kind == Kind::Pdf,
            // What makes one file of each looks at the first alone.
            _ if work.len() > 1 => {
                *order.what == What::Pdf && matches!(kind, Kind::Picture | Kind::Drawing)
            }
            _ => true,
        });
        if !can {
            return failed(work.len(), at, NotMade::Nothing);
        }
    }
    let Some(kind) = kind_of(&sources[0]) else {
        return failed(work.len(), 0, NotMade::Nothing);
    };
    let into = task.folder(at);
    if let Err(error) = fs::create_dir(&into) {
        return failed(work.len(), 0, error.into());
    }
    let mut one = Work {
        what: order.what,
        kind,
        sources: &sources,
        passwords: order.passwords,
        into: &into,
        tell,
        cancel,
    };
    // The one of them that is to blame, when it is not the first.
    let mut blamed = 0;
    let made = guarded(|| make(&mut one, &mut blamed)).unwrap_or(Err(NotMade::Broken));
    let mut made = match made {
        Ok(made) if made.is_empty() => return failed(work.len(), 0, NotMade::Nothing),
        Ok(made) => made,
        Err(why) => return failed(work.len(), blamed, why),
    };
    for made in &mut made {
        made.source = work[0];
    }
    let mut came = vec![Ok(made)];
    came.resize(work.len(), Ok(Vec::new()));
    if task.is_sound(at, &came) {
        came
    } else {
        failed(work.len(), 0, NotMade::Broken)
    }
}

/// Whether `source` is a file with an end: reading a pipe would wait for ever.
fn is_file(source: &Path) -> Result<(), NotMade> {
    if fs::metadata(source)?.is_file() {
        Ok(())
    } else {
        Err(NotMade::Nothing)
    }
}

/// Who makes it. When it is made of several and one of them is why it is not, `blamed` is its place among
/// them.
fn make(work: &mut Work<'_>, blamed: &mut usize) -> Result<Vec<Made>, NotMade> {
    match work.kind {
        Kind::Picture | Kind::Drawing if *work.what == What::Pdf => paper::make(work, blamed),
        Kind::Picture | Kind::Drawing => picture::make(work),
        Kind::Pdf => pdf::make(work, blamed),
        Kind::Workbook if *work.what == What::Csv => table::make(work),
        Kind::Hwp | Kind::Hwpx | Kind::Office | Kind::Workbook => document::make(work),
        Kind::Table => table::make(work),
        Kind::Sound | Kind::Video => media::make(work),
        // Packed again by the jobs that pack and unpack, which this crate knows nothing of.
        Kind::Archive => Err(NotMade::Nothing),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &str) -> Vec<PathBuf> {
        names.split(' ').map(PathBuf::from).collect()
    }

    fn works(what: &What, names: &str, together: bool) -> Vec<Vec<usize>> {
        let sources = paths(names);
        let order = Order {
            what,
            sources: &sources,
            together,
            passwords: &[],
        };
        Task::new(&order, Path::new("into")).works()
    }

    #[test]
    fn all_are_one_work_or_each_is_one() {
        assert_eq!(works(&What::Pdf, "a.png b.svg", true), [[0, 1]]);
        assert_eq!(works(&What::Pdf, "a.png b.svg", false), [[0], [1]]);
        let nothing = Order {
            what: &What::Merged,
            sources: &[],
            together: true,
            passwords: &[],
        };
        let works = Task::new(&nothing, Path::new("into")).works();
        assert_eq!(works, [[0; 0]; 0]);
    }

    #[test]
    fn only_what_becomes_one_file_is_made_of_several() {
        let folder = tempfile::tempdir().expect("a folder");
        for (what, name) in [
            (What::Text, "a.pdf"),
            (What::Pdf, "a.hwp"),
            (What::Merged, "a.png"),
        ] {
            let source = folder.path().join(name);
            fs::write(&source, b"").expect("a file");
            let order = Order {
                what: &what,
                sources: &[source.clone(), source],
                together: true,
                passwords: &[],
            };
            let task = Task::new(&order, folder.path());
            let results = all(task, &mut |_| {}, &CancelToken::new());
            assert_eq!(results, [Err(NotMade::Nothing), Ok(Vec::new())]);
        }
    }

    #[test]
    fn a_file_opens_with_any_of_the_passwords() {
        let passwords = ["a", "b", "c"].map(|text| Password::new(text.to_owned()));
        let open = |right: Option<&str>, passwords: &[Password]| {
            let mut tried = 0;
            let made = opened(passwords, |password| {
                tried += 1;
                let is_right = right.is_none() || password.map(Password::text) == right;
                is_right.then_some(()).ok_or(NotMade::Password)
            });
            (made, tried)
        };
        assert_eq!(open(None, &passwords), (Ok(()), 1));
        assert_eq!(open(Some("b"), &passwords), (Ok(()), 3));
        assert_eq!(open(Some("d"), &passwords), (Err(NotMade::Password), 4));
        assert_eq!(open(Some("a"), &[]), (Err(NotMade::Password), 1));
        let broken = opened(&passwords, |_| Err::<(), _>(NotMade::Broken));
        assert_eq!(broken, Err(NotMade::Broken));
    }

    /// Has `f` do something with a work of `source` in an empty folder.
    fn with_work<T>(source: &str, f: impl FnOnce(&Work<'_>) -> T) -> T {
        let folder = tempfile::tempdir().expect("a folder");
        f(&Work {
            what: &What::Pdf,
            kind: Kind::Picture,
            sources: &paths(source),
            passwords: &[],
            into: folder.path(),
            tell: &mut |_| {},
            cancel: &CancelToken::new(),
        })
    }

    #[test]
    fn a_name_fits_a_disk() {
        assert_eq!(
            with_work("in/사진.tar.png", |work| work.named("_암호.pdf")),
            OsStr::new("사진.tar_암호.pdf")
        );
        for letter in ["a", "가", "😀"] {
            let source = format!("{}.png", letter.repeat(300));
            let name = with_work(&source, |work| work.named(".pdf"));
            assert!(length_of(&name) <= LONGEST_NAME);
            assert!(length_of(&name) > LONGEST_NAME - 4);
            assert_eq!(Path::new(&name).extension(), Some(OsStr::new("pdf")));
        }
    }

    #[test]
    fn a_place_that_is_taken_is_not_given() {
        with_work("a.png", |work| {
            for name in ["a.png", "a (2).png", "a (3).png"] {
                let place = work.place(OsStr::new("a.png"));
                assert_eq!(place, work.into.join(name));
                fs::write(place, b"").expect("a file");
            }
        });
    }

    #[test]
    fn only_what_lies_in_its_own_folder_is_sound() {
        let order = Order {
            what: &What::Pdf,
            sources: &[],
            together: false,
            passwords: &[],
        };
        let task = Task::new(&order, Path::new("into"));
        for (path, name, sound) in [
            ("into/3/a.pdf", "a.pdf", true),
            ("into/3/a/b", "a", true),
            ("into/2/a.pdf", "a.pdf", false),
            ("into/3", "a", false),
            ("into/3/../2/a", "a", false),
            ("elsewhere", "a", false),
            ("into/3/a", "../a", false),
            ("into/3/a", "a/b", false),
            ("into/3/a", "a/", false),
            ("into/3/a", "..", false),
            ("into/3/a", "", false),
        ] {
            let made = Made::new(path.into(), name.into());
            let came = vec![Ok(vec![made])];
            assert_eq!(task.is_sound(3, &came), sound, "{path} {name}");
        }
    }

    #[test]
    fn it_goes_forward_over_all_and_a_failure_stops_nothing() {
        let folder = tempfile::tempdir().expect("a folder");
        let sources: Vec<PathBuf> = ["a.zip", "b", "c.zip"]
            .iter()
            .map(|name| folder.path().join(name))
            .collect();
        for source in &sources {
            fs::write(source, b"").expect("a file");
        }
        let into = folder.path().join("into");
        fs::create_dir(&into).expect("a folder");
        let order = Order {
            what: &What::Zip,
            sources: &sources,
            together: false,
            passwords: &[],
        };
        let mut told = Vec::new();
        let results = all(
            Task::new(&order, &into),
            &mut |progress| told.push(progress),
            &CancelToken::new(),
        );
        assert_eq!(results, vec![Err(NotMade::Nothing); 3]);
        let sources: Vec<usize> = told.iter().map(|progress| progress.source).collect();
        assert_eq!(sources, [0, 1, 2]);
        assert!(told[0].done.abs() < 0.001 && told[2].done > 0.6);
        assert_eq!(fs::read_dir(&into).expect("a folder").count(), 0);
    }

    #[test]
    fn the_source_at_work_is_told_by_the_share() {
        for count in [1, 3, 7, 200] {
            for at in 0..count {
                let within = share(at, count) * share(count, 1);
                assert_eq!(index(within, count), at);
            }
            assert_eq!(index(share(count, 1), count), count - 1);
            // Also when all but nothing of it is done.
            for (at, part) in (0..count).flat_map(|at| [(at, 0.0), (at, 0.5), (at, 0.9999)]) {
                let within = within(at, part, count);
                assert!((share(at, count)..share(at + 1, count)).contains(&within));
                assert_eq!(index(within * share(count, 1), count), at);
            }
        }
    }
}
