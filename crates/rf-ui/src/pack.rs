//! What 압축하기… (ARC-03) asks for, as its window holds it: the archive's name and folder, what it
//! is made as, how small, locked with which password and cut into which pieces. The window works
//! on a [`PackDraft`], which says what is wrong with it or gives the job.

use rf_core::{Os, VPath};
use rf_jobs::{ConflictPolicy, ErrorPolicy, JobId, PackSpec};
use rf_vfs::{Lock, PackFormat, PackHow, Password, Strength};

use crate::dialogs::{name_problem, stem_end};
use crate::format::style;
use crate::search::read_size;
use crate::words;

/// What the windows call an MB ([`crate::format::Style`]). It is also the smallest piece an archive is cut
/// into: a typing error (`10 KB` for `10 MB`) would fill the folder with files.
fn mb() -> u64 {
    style().thousand().pow(2)
}

/// What the archive is cut into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Split {
    /// Nothing: it is one file.
    #[default]
    Whole,
    Mb10,
    /// What many mail services take.
    Mb25,
    Mb100,
    /// A CD.
    Mb700,
    /// The largest file of a FAT32 disk.
    Gb4,
    /// What [`PackForm::piece`] says.
    Own,
}

impl Split {
    pub const ALL: [Split; 7] = [
        Split::Whole,
        Split::Mb10,
        Split::Mb25,
        Split::Mb100,
        Split::Mb700,
        Split::Gb4,
        Split::Own,
    ];

    /// How large a piece is at most, where that is given, with MBs of `mb` bytes.
    fn bytes(self, mb: u64) -> Option<u64> {
        match self {
            Split::Whole | Split::Own => None,
            Split::Mb10 => Some(10 * mb),
            Split::Mb25 => Some(25 * mb),
            Split::Mb100 => Some(100 * mb),
            Split::Mb700 => Some(700 * mb),
            Split::Gb4 => Some(u64::from(u32::MAX)),
        }
    }

    /// The one for pieces of `size`, and what the field says then.
    fn of(size: Option<u64>) -> (Split, String) {
        let Some(size) = size else {
            return (Split::Whole, String::new());
        };
        // One that was chosen when an MB was the other one is the same choice.
        let known = Split::ALL.into_iter().find(|split| {
            [1 << 20, 1_000_000]
                .map(|mb| split.bytes(mb))
                .contains(&Some(size))
        });
        let mb = mb();
        match known {
            Some(split) => (split, String::new()),
            None if size.is_multiple_of(mb) => (Split::Own, (size / mb).to_string()),
            None => (Split::Own, format!("{size} B")),
        }
    }
}

/// The text fields of the window, in the order they show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackField {
    Name,
    Password,
    /// The password once more.
    Again,
    Piece,
}

impl PackField {
    pub const ALL: [PackField; 4] = [
        PackField::Name,
        PackField::Password,
        PackField::Again,
        PackField::Piece,
    ];
}

/// The fields and the choices of the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackForm {
    /// The archive's name, without what it ends in.
    pub name: String,
    pub format: PackFormat,
    pub strength: Strength,
    pub password: Password,
    pub again: Password,
    /// The passwords show as they are typed.
    pub shown: bool,
    /// The password locks the names too, where the format can do that.
    pub names: bool,
    pub split: Split,
    /// The size of a piece for [`Split::Own`], in MB when it says no unit.
    pub piece: String,
}

/// Why the window cannot make its archive yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackProblem {
    NoName,
    /// The name cannot be a name; the text says why.
    BadName(String),
    /// The archive was to be locked, and its password is not known any more.
    NoPassword,
    /// The password was typed only once.
    PasswordOnce,
    PasswordsDiffer,
    NoPiece,
    BadPiece,
}

impl PackProblem {
    /// Whether something is wrong, rather than not said yet.
    pub fn warns(&self) -> bool {
        match self {
            PackProblem::BadName(_) | PackProblem::PasswordsDiffer | PackProblem::BadPiece => true,
            PackProblem::NoName
            | PackProblem::NoPassword
            | PackProblem::PasswordOnce
            | PackProblem::NoPiece => false,
        }
    }

    /// The field it is about.
    pub fn field(&self) -> PackField {
        match self {
            PackProblem::NoName | PackProblem::BadName(_) => PackField::Name,
            PackProblem::NoPassword => PackField::Password,
            PackProblem::PasswordOnce | PackProblem::PasswordsDiffer => PackField::Again,
            PackProblem::NoPiece | PackProblem::BadPiece => PackField::Piece,
        }
    }
}

/// The window that makes an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackDraft {
    pub sources: Vec<VPath>,
    /// The folder the archive goes into.
    pub folder: VPath,
    pub form: PackForm,
    /// The pane it was asked for in, which selects the archive once it is made; none for one that
    /// goes on with a job of the last run.
    pub origin: Option<usize>,
    /// Another number for each window: its fields take their texts then.
    pub serial: i32,
    /// The job of the last run that this one is made in place of: it had a password, which is
    /// written nowhere.
    pub replaces: Option<JobId>,
}

impl PackDraft {
    /// The window for an archive of `sources` called `name` in `folder`, made as `format` and
    /// `strength` say.
    pub fn new(
        sources: Vec<VPath>,
        name: String,
        folder: VPath,
        (format, strength): (PackFormat, Strength),
        origin: usize,
        serial: i32,
    ) -> PackDraft {
        PackDraft {
            sources,
            folder,
            form: PackForm {
                name,
                format,
                strength,
                password: Password::new(""),
                again: Password::new(""),
                shown: false,
                names: false,
                split: Split::Whole,
                piece: String::new(),
            },
            origin: Some(origin),
            serial,
            replaces: None,
        }
    }

    /// The window that makes again what the job `id` of the last run was to make; `None` when
    /// `spec` names no file.
    pub fn again(id: JobId, spec: PackSpec, serial: i32) -> Option<PackDraft> {
        let folder = spec.target.parent()?;
        let file = spec.target.file_name()?.to_string_lossy().into_owned();
        let name = without_ending(&file, spec.how.format).to_owned();
        let how = (spec.how.format, spec.how.strength);
        let (split, piece) = Split::of(spec.piece);
        let mut draft = PackDraft::new(spec.sources, name, folder, how, 0, serial);
        draft.form.split = split;
        draft.form.piece = piece;
        draft.origin = None;
        draft.replaces = Some(id);
        Some(draft)
    }

    /// The text of the field `field`.
    pub fn text(&self, field: PackField) -> &str {
        match field {
            PackField::Name => &self.form.name,
            PackField::Password => self.form.password.text(),
            PackField::Again => self.form.again.text(),
            PackField::Piece => &self.form.piece,
        }
    }

    /// The field `field` holds `text` now.
    pub fn edit(&mut self, field: PackField, text: &str) {
        let form = &mut self.form;
        match field {
            PackField::Name => text.clone_into(&mut form.name),
            PackField::Password => form.password = Password::new(text),
            PackField::Again => form.again = Password::new(text),
            PackField::Piece => text.clone_into(&mut form.piece),
        }
    }

    /// The first thing that keeps the window from making its archive.
    pub fn problem(&self) -> Option<PackProblem> {
        self.spec(ErrorPolicy::Continue).err()
    }

    /// The job that makes the archive, which does about an item that fails what `errors` says.
    pub fn spec(&self, errors: ErrorPolicy) -> Result<PackSpec, PackProblem> {
        let form = &self.form;
        let name = without_ending(form.name.trim(), form.format).trim_end();
        if name.is_empty() {
            return Err(PackProblem::NoName);
        }
        let file = format!("{name}.{}", form.format.ending());
        if let Some(why) = name_problem(&file, Os::CURRENT) {
            return Err(PackProblem::BadName(why));
        }
        let target = self
            .folder
            .join(&file)
            .map_err(|_| PackProblem::BadName(words::name_is_dots().to_owned()))?;
        Ok(PackSpec {
            sources: self.sources.clone(),
            target,
            how: PackHow {
                format: form.format,
                strength: form.strength,
                lock: self.lock()?,
            },
            piece: self.piece()?,
            conflict: ConflictPolicy::Ask,
            errors,
        })
    }

    fn lock(&self) -> Result<Lock, PackProblem> {
        let form = &self.form;
        if !form.format.takes_password() {
            return Ok(Lock::None);
        }
        let (password, again) = (form.password.text(), form.again.text());
        if password.is_empty() && again.is_empty() {
            return match self.replaces {
                Some(_) => Err(PackProblem::NoPassword),
                None => Ok(Lock::None),
            };
        }
        if again.is_empty() {
            return Err(PackProblem::PasswordOnce);
        }
        if password != again {
            return Err(PackProblem::PasswordsDiffer);
        }
        Ok(Lock::With {
            password: form.password.clone(),
            names: form.names && form.format.hides_names(),
        })
    }

    fn piece(&self) -> Result<Option<u64>, PackProblem> {
        let form = &self.form;
        if form.split != Split::Own {
            return Ok(form.split.bytes(mb()));
        }
        let text = form.piece.trim();
        if text.is_empty() {
            return Err(PackProblem::NoPiece);
        }
        match read_size(text, mb()) {
            Some(size) if size >= mb() => Ok(Some(size)),
            _ => Err(PackProblem::BadPiece),
        }
    }
}

/// `name` without what files of `format` end in, when it says that itself.
fn without_ending(name: &str, format: PackFormat) -> &str {
    let Some(at) = name.len().checked_sub(format.ending().len() + 1) else {
        return name;
    };
    match name.split_at_checked(at) {
        Some((before, ending))
            if ending.starts_with('.') && ending[1..].eq_ignore_ascii_case(format.ending()) =>
        {
            before
        }
        _ => name,
    }
}

/// What an archive of `sources` in `folder` is called, without its ending: as the one item is,
/// which is a folder for `one_is_dir`, or else as the folder they are in.
pub fn archive_name(sources: &[VPath], one_is_dir: bool, folder: &VPath) -> String {
    let named = match sources {
        [one] => one.file_name().map(|name| {
            let name = name.to_string_lossy();
            name[..stem_end(&name, one_is_dir)].to_owned()
        }),
        _ => folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned()),
    };
    named.unwrap_or_else(|| words::pack_no_name().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> VPath {
        VPath::local(std::env::temp_dir()).expect("a folder")
    }

    fn at(name: &str) -> VPath {
        folder().join(name).expect("a name")
    }

    fn draft() -> PackDraft {
        let how = (PackFormat::Zip, Strength::Normal);
        PackDraft::new(vec![at("문서")], "문서".into(), folder(), how, 0, 1)
    }

    /// The draft after `change`.
    fn with(change: impl FnOnce(&mut PackForm)) -> PackDraft {
        let mut draft = draft();
        change(&mut draft.form);
        draft
    }

    fn target(draft: &PackDraft) -> VPath {
        draft.spec(ErrorPolicy::Continue).expect("a job").target
    }

    #[test]
    fn one_item_names_the_archive_and_many_take_the_folders_name() {
        let folder = at("여행");
        let item = |name: &str| folder.join(name).expect("a name");
        for (name, is_dir, archive) in [
            ("보고서.docx", false, "보고서"),
            ("사진.tar.gz", false, "사진.tar"),
            (".bashrc", false, ".bashrc"),
            ("2026.12", true, "2026.12"),
        ] {
            assert_eq!(archive_name(&[item(name)], is_dir, &folder), archive);
        }
        let two = [item("a"), item("b")];
        assert_eq!(archive_name(&two, false, &folder), "여행");
        // The top of a disk has no name of its own.
        let mut top = folder.clone();
        while let Some(above) = top.parent() {
            top = above;
        }
        assert_eq!(archive_name(&two, false, &top), "압축 파일");
    }

    #[test]
    fn the_name_gets_its_ending_once() {
        for (format, name, file) in [
            (PackFormat::Zip, "문서", "문서.zip"),
            (PackFormat::Zip, " 문서.ZIP ", "문서.zip"),
            (PackFormat::Zip, "문서.7z", "문서.7z.zip"),
            (PackFormat::TarGz, "문서.tar.gz", "문서.tar.gz"),
            (PackFormat::TarGz, "문서.gz", "문서.gz.tar.gz"),
            (PackFormat::SevenZ, "글", "글.7z"),
        ] {
            let draft = with(|form| {
                form.name = name.into();
                form.format = format;
            });
            assert_eq!(target(&draft), at(file), "{name}");
        }
    }

    #[test]
    fn the_dialog_says_what_is_wrong() {
        type Change = fn(&mut PackForm);
        let cases: [(Change, Option<PackProblem>); 12] = [
            (|_| {}, None),
            (|form| form.name = "  ".into(), Some(PackProblem::NoName)),
            (|form| form.name = ".zip".into(), Some(PackProblem::NoName)),
            (
                |form| form.name = "a/b".into(),
                Some(PackProblem::BadName(words::name_has_character('/'))),
            ),
            (
                |form| form.password = Password::new("비밀"),
                Some(PackProblem::PasswordOnce),
            ),
            (
                |form| form.again = Password::new("비밀"),
                Some(PackProblem::PasswordsDiffer),
            ),
            (
                |form| {
                    form.password = Password::new("비밀");
                    form.again = Password::new("비밀 ");
                },
                Some(PackProblem::PasswordsDiffer),
            ),
            (
                |form| {
                    form.password = Password::new("비밀");
                    form.again = Password::new("비밀");
                },
                None,
            ),
            (|form| form.split = Split::Own, Some(PackProblem::NoPiece)),
            (
                |form| {
                    form.split = Split::Own;
                    form.piece = "크게".into();
                },
                Some(PackProblem::BadPiece),
            ),
            (
                |form| {
                    form.split = Split::Own;
                    form.piece = "10 KB".into();
                },
                Some(PackProblem::BadPiece),
            ),
            // What a piece was to be does not matter while there are none.
            (|form| form.piece = "크게".into(), None),
        ];
        for (at, (change, problem)) in cases.into_iter().enumerate() {
            assert_eq!(with(change).problem(), problem, "case {at}");
        }
    }

    #[test]
    fn a_format_without_a_password_makes_an_open_archive() {
        let locked = |format| {
            let draft = with(|form| {
                form.format = format;
                form.password = Password::new("비밀");
                form.again = Password::new("비밀");
                form.names = true;
            });
            draft.spec(ErrorPolicy::Continue).expect("a job").how.lock
        };
        let with = |names| Lock::With {
            password: Password::new("비밀"),
            names,
        };
        assert_eq!(locked(PackFormat::SevenZ), with(true));
        // A ZIP shows its names, whatever was chosen for a 7z before.
        assert_eq!(locked(PackFormat::Zip), with(false));
        assert_eq!(locked(PackFormat::TarXz), Lock::None);
    }

    #[test]
    fn the_pieces_are_as_large_as_was_chosen() {
        for (split, piece, bytes) in [
            (Split::Whole, "", None),
            (Split::Mb25, "", Some(25 << 20)),
            (Split::Gb4, "", Some((4 << 30) - 1)),
            (Split::Own, "50", Some(50 << 20)),
            (Split::Own, "1.5", Some(3 << 19)),
            (Split::Own, "2 GB", Some(2 << 30)),
        ] {
            let draft = with(|form| {
                form.split = split;
                form.piece = piece.into();
            });
            let spec = draft.spec(ErrorPolicy::Continue).expect("a job");
            assert_eq!(spec.piece, bytes, "{split:?} {piece}");
            // And as the window starts with them again.
            let again = PackDraft::again(JobId(7), spec, 2).expect("a window");
            assert_eq!(again.piece(), Ok(bytes), "{split:?} {piece}");
            assert_eq!(again.form.split, split);
        }
    }

    /// The password is gone with the last run: without it an open archive would be made of what was
    /// to be locked.
    #[test]
    fn a_job_of_the_last_run_asks_for_its_password_again() {
        let mut spec = draft().spec(ErrorPolicy::Continue).expect("a job");
        spec.how.lock = Lock::Forgotten;
        let mut again = PackDraft::again(JobId(7), spec.clone(), 2).expect("a window");
        assert_eq!(again.problem(), Some(PackProblem::NoPassword));
        assert_eq!(again.form.name, "문서");
        again.edit(PackField::Password, "비밀");
        again.edit(PackField::Again, "비밀");
        let made = again.spec(ErrorPolicy::Continue).expect("a job");
        assert_eq!((made.target, made.sources), (spec.target, spec.sources));
        assert!(made.how.lock.password().is_some());
    }

    #[test]
    fn no_password_is_written_where_the_window_is() {
        let draft = with(|form| {
            form.password = Password::new("비밀");
            form.again = Password::new("비밀");
        });
        assert!(!format!("{draft:?}").contains("비밀"));
    }
}
