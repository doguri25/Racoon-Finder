//! Files converted as the app does it: by the program itself, which it starts once more. Whatever becomes
//! of that, this one goes on.

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use image::{ImageFormat, Rgb, RgbImage};
use rf_convert::{
    CancelToken, Files, NotMade, Order, PictureFormat, Progress, Results, What, convert,
};
use rf_core::VPath;
use rf_jobs::testkit::ScriptedResolver;
use rf_jobs::{
    ConvertSpec, ErrorPolicy, ExecEnv, JobId, JobReport, JobSpec, Outcome, Resolver, execute,
};
use rf_preview::apart::{command, read_with};
use rf_vfs::{Lock, Password, Vfs};

#[path = "../../../crates/rf-convert/tests/small/mod.rs"]
mod small;

const PNG: What = What::Pictures {
    format: PictureFormat::Png,
    long_side: None,
};
const JPG: What = What::Pictures {
    format: PictureFormat::Jpeg,
    long_side: None,
};

/// One test at a time: they look for the program they started.
static ONE: Mutex<()> = Mutex::new(());

/// A folder with files, and an empty one for what is made of them.
struct Desk {
    folder: tempfile::TempDir,
    _one: MutexGuard<'static, ()>,
}

/// The app that was built with these tests.
fn app() -> PathBuf {
    let own = std::env::current_exe().expect("a path");
    let name = format!("{}{}", env!("CARGO_PKG_NAME"), std::env::consts::EXE_SUFFIX);
    let app = own.ancestors().skip(1).map(|folder| folder.join(&name));
    let app = app.into_iter().find(|app| app.is_file());
    app.expect("the app is built")
}

impl Desk {
    /// Has the files converted by the app.
    fn new() -> Desk {
        read_with(app());
        let folder = tempfile::tempdir().expect("a folder");
        fs::create_dir(folder.path().join("made")).expect("a folder");
        fs::create_dir(folder.path().join("sub")).expect("a folder");
        Desk {
            folder,
            _one: ONE.lock().unwrap_or_else(PoisonError::into_inner),
        }
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.folder.path().join(name);
        fs::write(&path, bytes).expect("a file");
        path
    }

    /// A picture of a side of `side` pixels, that takes a while when it is large.
    fn picture(&self, name: &str, side: u32) -> PathBuf {
        let path = self.folder.path().join(name);
        let image = RgbImage::from_fn(side, side, |x, y| {
            let [_, high, low, _] = (x * x + y * 77).to_be_bytes();
            Rgb([high, low, low])
        });
        image
            .save_with_format(&path, ImageFormat::Png)
            .expect("a picture");
        path
    }

    fn convert(
        &self,
        what: &What,
        sources: &[PathBuf],
        cancel: &CancelToken,
        tell: &mut dyn FnMut(Progress),
    ) -> Results {
        let into = self.folder.path().join("made");
        let order = Order {
            what,
            sources,
            together: false,
            passwords: &[],
        };
        convert(&order, &into, tell, cancel)
    }

    /// The job of the app that makes `what` of `sources`, or one file of all of them.
    fn job(
        &self,
        what: What,
        sources: &[PathBuf],
        together: bool,
        lock: Lock,
        resolver: &dyn Resolver,
    ) -> JobReport {
        let spec = ConvertSpec {
            sources: sources
                .iter()
                .map(VPath::local)
                .map(Result::unwrap)
                .collect(),
            what,
            together,
            tail: String::new(),
            lock,
            errors: ErrorPolicy::Continue,
        };
        let vfs = Vfs::with_local();
        let env = ExecEnv::new(&vfs, resolver).converter(Some(&Files));
        let report = execute(JobId::generate(), &JobSpec::Convert(spec), &env);
        let left = fs::read_dir(self.folder.path()).expect("a folder");
        let left = left.flatten().find(|item| {
            let name = item.file_name();
            name.to_string_lossy().ends_with(".rfpart")
        });
        assert!(left.is_none(), "{left:?}");
        report
    }

    /// The names of what `report` says was made, which is there.
    fn names(report: &JobReport) -> Vec<String> {
        assert_eq!(report.outcome, Outcome::Completed, "{:?}", report.failures);
        let name = |path: &VPath| {
            let path = path.as_local().expect("a place on a disk");
            assert!(path.exists(), "{}", path.display());
            let name = path.file_name().expect("a name");
            name.to_string_lossy().into_owned()
        };
        report.outputs.iter().map(name).collect()
    }

    /// How many folders there are for what was made.
    fn made(&self) -> usize {
        let items = fs::read_dir(self.folder.path().join("made"));
        items.expect("a folder").count()
    }
}

#[test]
fn each_file_is_made_or_says_why_not() {
    let desk = Desk::new();
    let drawing = "<svg xmlns='http://www.w3.org/2000/svg' width='100' height='50'>\
                   <rect width='100' height='50' fill='red'/></svg>";
    let sources = [
        desk.picture("가.png", 40),
        desk.put("broken.png", b"no picture"),
        desk.put("drawing.svg", drawing.as_bytes()),
        desk.picture("sub/가.png", 50),
        desk.put("a.txt", b"no picture"),
    ];
    let mut told = Vec::new();
    let tell = &mut |progress| told.push(progress);
    let results = desk.convert(&JPG, &sources, &CancelToken::new(), tell);
    assert_eq!(results.len(), 5);
    for (at, name, size) in [
        (0, "가.jpg", 40),
        (2, "drawing.jpg", 2000),
        (3, "가.jpg", 50),
    ] {
        let made = results[at].as_ref().expect("it is made");
        assert_eq!((made.len(), made[0].source), (1, at));
        assert_eq!(made[0].name, name);
        let bytes = fs::read(&made[0].path).expect("the file");
        let kind = rf_preview::PictureKind::Jpeg;
        let limits = rf_preview::Limits::PREVIEW;
        let shown = rf_preview::read(&bytes, kind, limits, &CancelToken::new());
        assert_eq!(shown.expect("a photo").width, size);
    }
    assert_eq!(results[1], Err(NotMade::Broken));
    assert_eq!(results[4], Err(NotMade::Nothing));
    assert_eq!(desk.made(), 3);

    let sources: Vec<usize> = told.iter().map(|progress| progress.source).collect();
    assert!((0..5).all(|at| sources.contains(&at)), "{sources:?}");
    assert!(told.windows(2).all(|two| two[0].done <= two[1].done));
}

/// The job and the one who makes the files are tried alone elsewhere: here the one takes what the other
/// made.
#[test]
fn the_job_finds_what_the_program_made() {
    let desk = Desk::new();
    let nobody = ScriptedResolver::new;
    let two = [desk.picture("가.png", 40), desk.picture("나.png", 50)];
    let photos = desk.job(JPG, &two, false, Lock::None, &nobody());
    assert_eq!(Desk::names(&photos), ["가.jpg", "나.jpg"]);

    let one = desk.job(What::Pdf, &two, true, Lock::None, &nobody());
    assert_eq!(Desk::names(&one), ["가.pdf"]);
    let pdf = [desk.folder.path().join("가.pdf")];

    let pages = What::Pages(PictureFormat::Png);
    let pages = desk.job(pages, &pdf, false, Lock::None, &nobody());
    assert_eq!(Desk::names(&pages), ["가"]);
    let folder = fs::read_dir(desk.folder.path().join("가"));
    assert_eq!(folder.expect("a folder").count(), 2);

    let lock = Lock::With {
        password: Password::new("열쇠".to_owned()),
        names: false,
    };
    let locked = desk.job(What::Locked, &pdf, false, lock, &nobody());
    let [locked] = Desk::names(&locked).try_into().expect("one");
    let locked = [desk.folder.path().join(locked)];
    let knows = ScriptedResolver::new()
        .on_password(Some("아님"))
        .on_password(Some("열쇠"));
    let open = desk.job(What::Unlocked, &locked, false, Lock::None, &knows);
    assert_eq!(Desk::names(&open).len(), 1);
    assert_eq!(knows.calls().len(), 2);
}

#[test]
fn a_cancel_ends_it_soon() {
    let desk = Desk::new();
    let one = desk.picture("large.png", 3000);
    let sources = vec![one; 20];
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let mut when = None;
    let tell = &mut |progress: Progress| {
        if progress.source == 1 && when.is_none() {
            when = Some(Instant::now());
            stop.cancel();
        }
    };
    let results = desk.convert(&PNG, &sources, &cancel, tell);
    assert!(when.expect("it got there").elapsed() < Duration::from_secs(10));
    assert!(results[0].is_ok());
    assert!(
        results[2..]
            .iter()
            .all(|result| *result == Err(NotMade::Cancelled))
    );
    let made = results.iter().filter(|result| result.is_ok()).count();
    assert_eq!(desk.made(), made);
}

#[test]
fn it_ends_when_nobody_is_there() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut child = command(&app(), "--convert-files").spawn().expect("it runs");
    drop(child.stdin.take());
    let begun = Instant::now();
    let ended = loop {
        if let Some(status) = child.try_wait().expect("it is there") {
            break status;
        }
        assert!(begun.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(!ended.success());
}

/// The programs that this one started to convert files, and their arguments.
#[cfg(target_os = "linux")]
fn programs() -> Vec<(u32, String)> {
    let own = format!("PPid:\t{}\n", std::process::id());
    let all = fs::read_dir("/proc").expect("a folder").flatten();
    all.filter_map(|item| {
        let id = item.file_name().to_str()?.parse().ok()?;
        let status = fs::read_to_string(item.path().join("status")).ok()?;
        let args = fs::read_to_string(item.path().join("cmdline")).ok()?;
        let is_one = status.contains(&own) && args.contains("--convert-files");
        is_one.then_some((id, args))
    })
    .collect()
}

#[cfg(target_os = "linux")]
#[test]
fn one_that_ends_it_does_not_stop_the_others() {
    let desk = Desk::new();
    let sources = [
        desk.picture("first.png", 40),
        desk.picture("large.png", 4000),
        desk.picture("last.png", 40),
    ];
    let mut ended = 0;
    let tell = &mut |progress: Progress| {
        if progress.source != 1 || ended > 0 {
            return;
        }
        for (id, args) in programs() {
            // Which files they are is nobody's business.
            assert!(!args.contains(".png") && !args.contains("made"), "{args}");
            let kill = std::process::Command::new("kill")
                .args(["-9", &id.to_string()])
                .status();
            assert!(kill.expect("it runs").success());
            ended += 1;
        }
    };
    let results = desk.convert(&JPG, &sources, &CancelToken::new(), tell);
    assert_eq!(ended, 1);
    assert!(results[0].is_ok(), "{results:?}");
    assert_eq!(results[1], Err(NotMade::TooMuch));
    assert!(results[2].is_ok(), "{results:?}");
    assert_eq!(desk.made(), 2);
    assert_eq!(programs(), []);
}

/// Everything that the menu of each kind of file says, as the tests of `rf-convert` look at it.
mod pairs {
    use super::{Desk, small};

    #[test]
    fn pictures_become_all_that_they_can() {
        let _desk = Desk::new();
        small::pictures();
        small::drawings();
    }

    #[test]
    fn pdf_files_become_all_that_they_can() {
        let _desk = Desk::new();
        small::pdf_files();
        small::pdf_files_that_are_not_merged();
    }

    #[test]
    fn documents_become_all_that_they_can() {
        let _desk = Desk::new();
        small::hangul_documents();
        small::office_documents();
        small::tables();
    }

    #[test]
    fn archives_are_left_to_the_jobs() {
        let _desk = Desk::new();
        small::archives();
    }

    #[cfg(unix)]
    #[test]
    fn songs_and_videos_become_all_that_they_can() {
        let _desk = Desk::new();
        small::songs_and_videos("pairs::songs_and_videos_become_all_that_they_can");
    }
}
