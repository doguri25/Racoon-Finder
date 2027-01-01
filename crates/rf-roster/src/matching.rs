//! Whose a file is, by its name: `15 김하늘.hwp`, `독서감상문(김하늘).hwp`, `30215.hwp`.
//!
//! Two errors hurt, and the second more than the first: a pupil who did not hand in counts as one who did,
//! and one who did is called missing. So a name is only [`Fit::Sure`] where nothing else can be meant, and
//! where anything points to a pupil the file is asked about and that pupil is among those it may be.
//!
//! The order of what is looked at: what was put behind a name goes (`(1)`, `최종`), then the days, then
//! come the whole names, the longest first, with the numbers beside them, and only where there is no name
//! a number alone, a name with one other letter and a given name.

use std::fmt;

use crate::class::{Class, Who};

mod guess;
mod lines;
mod look;
mod marks;
mod names;
mod numbers;
mod rows;
mod seen;
mod told;

use look::Look;
use names::Names;
use numbers::Stated;
use seen::{Seen, stem};
use told::{Say, Told};

/// Why a file is somebody's, or why it has to be asked whose it is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Name,
    /// A number with grade and class: `30215`.
    SchoolNumber,
    /// The folder is the pupil's, and the file says nothing else.
    Folder,
    /// A person said so.
    Given,

    /// The name is of one pupil and this number of another one or of nobody.
    OtherNumber(u16),
    /// The name is in the list, and the file says that it is of another class.
    OtherClass,
    SameName,
    NumberOnly,
    GivenNameOnly,
    /// One letter is another one than in the list, or the end of the name is cut off.
    OneLetter,
    FolderDiffers,
    /// The name may be a part of another word, or a word itself.
    InAWord,
    /// The file is for the pupil or about the pupil: `이바다에게 쓰는 편지`.
    About,
    TwoNames,
}

/// Tells no number: it is that of a pupil.
impl fmt::Debug for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Why::Name => "Name",
            Why::SchoolNumber => "SchoolNumber",
            Why::Folder => "Folder",
            Why::Given => "Given",
            Why::OtherNumber(_) => "OtherNumber(..)",
            Why::OtherClass => "OtherClass",
            Why::SameName => "SameName",
            Why::NumberOnly => "NumberOnly",
            Why::GivenNameOnly => "GivenNameOnly",
            Why::OneLetter => "OneLetter",
            Why::FolderDiffers => "FolderDiffers",
            Why::InAWord => "InAWord",
            Why::About => "About",
            Why::TwoNames => "TwoNames",
        })
    }
}

/// Whose a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fit {
    /// More than one: the work of a group. Never nobody.
    Sure {
        who: Vec<Who>,
        why: Why,
    },
    /// Those it may be of, the likeliest first. Never nobody.
    Ask {
        who: Vec<Who>,
        why: Why,
    },
    Nobody,
}

/// A pupil as the numbers of a file name are compared with.
struct Listed {
    who: Who,
    number: Option<u16>,
    /// The place of the class.
    class: usize,
    left: bool,
}

/// The names and numbers of some classes, for many files. It is built once and keeps nothing of a file.
///
/// Who has left is in it: a file with the whole name is known to be of that pupil, and of nobody else. But
/// where a name is in doubt nobody who has left is proposed.
pub struct Matcher {
    names: Names,
    pupils: Vec<Listed>,
    /// The classes without their pupils.
    classes: Vec<Class>,
}

impl fmt::Debug for Matcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Matcher")
            .field("classes", &self.classes.len())
            .field("pupils", &self.pupils.len())
            .field("names", &self.names.count())
            .finish()
    }
}

impl Matcher {
    pub fn new(classes: &[&Class]) -> Matcher {
        let listed = classes.iter().enumerate().flat_map(|(at, class)| {
            class.pupils.iter().map(move |pupil| Listed {
                who: Who {
                    class: class.id,
                    pupil: pupil.id,
                },
                number: pupil.number,
                class: at,
                left: pupil.left,
            })
        });
        let bare = classes.iter().map(|class| Class {
            id: class.id,
            name: String::new(),
            grade: class.grade,
            room: class.room,
            pupils: Vec::new(),
        });
        Matcher {
            names: Names::new(classes),
            pupils: listed.collect(),
            classes: bare.collect(),
        }
    }

    /// Whose the file `name` is. `name` has its ending, and `folder` is the name of the folder it is in, when
    /// that may be a pupil's own.
    pub fn file(&self, name: &str, folder: Option<&str>) -> Fit {
        let seen = Seen::new(name);
        let file = self.told(&Look::of_file(self, &seen.text[..stem(&seen.text)]));
        let say = match folder {
            Some(folder) => file.within(self.of_folder(folder)),
            None => file.say,
        };
        let all = |who: Vec<usize>| {
            who.into_iter()
                .map(|owner| self.pupils[owner].who)
                .collect()
        };
        match say {
            Say::Sure(who, why) => Fit::Sure { who: all(who), why },
            Say::Ask(who, why) => Fit::Ask { who: all(who), why },
            Say::Nobody => Fit::Nobody,
        }
    }

    /// The pupil whose own folder `name` is, when that is sure.
    pub fn folder(&self, name: &str) -> Option<Who> {
        match self.of_folder(name).say {
            Say::Sure(who, _) if who.len() == 1 => Some(self.pupils[who[0]].who),
            _ => None,
        }
    }

    /// The pupils named in the first lines of a document, the likeliest first and at most three, each with
    /// the words that say so (`3 이바다`). It is a proposal and never sure: a text may be about a friend.
    pub fn first_lines(&self, text: &str) -> Vec<(Who, String)> {
        let found = lines::named(self, text).into_iter();
        found
            .map(|(owner, words)| (self.pupils[owner].who, words))
            .collect()
    }

    fn of_folder(&self, name: &str) -> Told {
        self.told(&Look::of_folder(self, &Seen::new(name).text))
    }

    /// Whether the number is this pupil's. One that only tells a class is that of all its pupils.
    fn agrees(&self, stated: &Stated, owner: usize) -> bool {
        let pupil = &self.pupils[owner];
        let says = guess::says_class(stated, &self.classes[pupil.class]);
        match stated.number {
            Some(number) => says != Some(false) && pupil.number == Some(number),
            None => says == Some(true),
        }
    }

    /// Whether the number cannot be this pupil's. One without a number in the list has any that nobody has.
    fn denies(&self, stated: &Stated, owner: usize) -> bool {
        let pupil = &self.pupils[owner];
        !self.is_of_class(stated, owner)
            || stated.number.is_some_and(|number| match pupil.number {
                Some(own) => own != number,
                None => self.with_number(stated).any(|other| other != owner),
            })
    }

    /// Whether the number may be of the class of this pupil.
    fn is_of_class(&self, stated: &Stated, owner: usize) -> bool {
        let class = &self.classes[self.pupils[owner].class];
        guess::says_class(stated, class) != Some(false)
    }

    /// Whether the number tells the grade, the room and the number of this pupil.
    fn is_exactly(&self, stated: &Stated, owner: usize) -> bool {
        let class = &self.classes[self.pupils[owner].class];
        stated.grade.is_some()
            && stated.grade == class.grade
            && stated.room.is_some()
            && stated.room == class.room
    }

    /// Whether no class here can be meant.
    fn is_of_no_class(&self, stated: &Stated) -> bool {
        let mut classes = self.classes.iter();
        classes.all(|class| guess::says_class(stated, class) == Some(false))
    }

    /// The pupils who have this number. Who has left has none any more.
    fn with_number(&self, stated: &Stated) -> impl Iterator<Item = usize> {
        (0..self.pupils.len()).filter(move |owner| {
            stated.number.is_some() && !self.pupils[*owner].left && self.agrees(stated, *owner)
        })
    }
}

/// Whether `name` is a file of a system or a program (`.DS_Store`, `~$…`, `Thumbs.db`): no work of anybody,
/// and not worth telling.
pub fn is_no_work(name: &str) -> bool {
    marks::is_left_behind(name)
}
