//! Paths by what they mean, for a computer that has other ones.
//!
//! - `known:documents/수업`: a folder of the user's own, wherever this computer has it, and the names
//!   from there, with `/` between them on every system. The name of the user's account is not in it.
//! - `windows:D:\자료`, `macos:/Volumes/자료`, `linux:/srv`: a path elsewhere as it was, for the same
//!   system alone. No letter of a drive is guessed.
//! - `uri:shell://trash`, `uri:collection://시험지`: a place that is no folder of a disk.
//!
//! The text may come from anybody, so what is taken is a form, and not what is left of some bad ones:
//! every path of Windows is taken apart by one function ([`windows`]), which knows a drive and a share
//! and nothing else. What [`Place::here`] gives is put together from what that found, and the server
//! that [`Place::server`] tells is the one in it.
//!
//! Nothing here looks at a disk or asks the system: [`Here`] says what there is to know.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::part::System;

/// A folder of the user's own that every computer has somewhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Known {
    Home,
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

impl Known {
    /// Every folder.
    pub const ALL: [Known; 7] = [
        Known::Home,
        Known::Desktop,
        Known::Documents,
        Known::Downloads,
        Known::Pictures,
        Known::Music,
        Known::Videos,
    ];

    /// Its name in a [`Place`].
    fn id(self) -> &'static str {
        match self {
            Known::Home => "home",
            Known::Desktop => "desktop",
            Known::Documents => "documents",
            Known::Downloads => "downloads",
            Known::Pictures => "pictures",
            Known::Music => "music",
            Known::Videos => "videos",
        }
    }
}

/// The computer a path is of: its system, and where the folders are that it has, as paths of that
/// system.
#[derive(Clone)]
pub struct Here {
    pub system: System,
    pub folders: Vec<(Known, String)>,
}

/// A path as a backup has it (see the module). Any text is one until it is asked where it is.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Place(String);

/// Where a [`Place`] is on this computer.
#[derive(Clone, PartialEq, Eq)]
pub enum Spot {
    /// A path of the system.
    Native(String),
    /// The address of a place of the app's.
    Uri(String),
}

/// Why a [`Place`] is nowhere on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NoPlace {
    /// It is a path of another system.
    OtherSystem,
    /// This computer has no such folder of the user's.
    NoFolder,
    /// A name in it is none here, or the path is in no form that is taken.
    BadName,
    /// It is no text that a backup of this format has.
    Unread,
}

const KNOWN: &str = "known";
const URI: &str = "uri";
/// How many characters [`Place::shown`] gives.
const SHOWN: usize = 300;
/// The most characters the name of a server has.
const LONGEST_SERVER: usize = 255;

/// The name of `system` in front of a path.
fn prefix(system: System) -> &'static str {
    match system {
        System::Windows => "windows",
        System::MacOs => "macos",
        System::Linux => "linux",
    }
}

/// What the text of a [`Place`] says, read in one way for all that ask.
enum Said<'a> {
    Known(Known, Vec<&'a str>),
    Windows(Windows<'a>),
    /// A path of the system, which is macOS or Linux.
    Unix(System, &'a str),
    Uri(&'a str),
}

/// A path of Windows taken apart.
struct Windows<'a> {
    root: Root<'a>,
    /// The names behind it, which are not looked at yet.
    names: Vec<&'a str>,
}

enum Root<'a> {
    Drive(char),
    Share { server: &'a str, share: &'a str },
}

impl Place {
    /// What `native`, a path of the computer `here`, is called in a backup: by the innermost of the
    /// known folders that it is in, or as it is.
    pub fn of(native: &str, here: &Here) -> Place {
        let inside = here.folders.iter().filter_map(|(known, folder)| {
            let names = names_below(native, folder, here.system)?;
            Some((names.len(), *known, names))
        });
        // The fewer names are left, the longer is the folder. Of two in one place, the home is the one
        // that every computer has.
        let innermost = inside.min_by_key(|&(left, known, _)| (left, known));
        Place(match innermost {
            Some((_, known, names)) => {
                let mut text = format!("{KNOWN}:{}", known.id());
                for name in names {
                    text.push('/');
                    text.push_str(name);
                }
                text
            }
            None => format!("{}:{native}", prefix(here.system)),
        })
    }

    /// What the address `uri` of a place of the app's is called in a backup: one of the shell's places
    /// or a collection. The others (what is in an archive, on a server, or was found) have none.
    pub fn of_uri(uri: &str) -> Option<Place> {
        is_own(uri).then(|| Place(format!("{URI}:{uri}")))
    }

    /// The text of it, for a file that has it among others.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Where it is on the computer `here`.
    pub fn here(&self, here: &Here) -> Result<Spot, NoPlace> {
        let windows = here.system == System::Windows;
        match self.read()? {
            Said::Known(known, names) => {
                let folder = here.folders.iter().find(|(there, _)| *there == known);
                let (_, folder) = folder.ok_or(NoPlace::NoFolder)?;
                if !names.iter().all(|name| is_name(name, here.system)) {
                    return Err(NoPlace::BadName);
                }
                let between = if windows { '\\' } else { '/' };
                let mut path = folder.clone();
                for name in names {
                    if !path.ends_with(between) {
                        path.push(between);
                    }
                    path.push_str(name);
                }
                Ok(Spot::Native(path))
            }
            Said::Windows(path) if windows => Ok(Spot::Native(path.to_string())),
            Said::Unix(system, path) if system == here.system => Ok(Spot::Native(path.to_owned())),
            Said::Windows(_) | Said::Unix(..) => Err(NoPlace::OtherSystem),
            Said::Uri(uri) => Ok(Spot::Uri(uri.to_owned())),
        }
    }

    /// The server that is asked when this place is opened on Windows: that of a `windows:` path that
    /// [`Place::here`] gives there. The user's own folders may be on one as well, by the choice of this
    /// computer and not of the backup, so that is not told.
    pub fn server(&self) -> Option<&str> {
        match self.read() {
            Ok(Said::Windows(Windows {
                root: Root::Share { server, .. },
                ..
            })) => Some(server),
            _ => None,
        }
    }

    /// The place for the user to read, when it is nowhere here: without the word in front, and not
    /// without an end, nor with characters that hide others or turn them around.
    pub fn shown(&self) -> String {
        let text = match self.0.split_once(':') {
            Some((KNOWN | URI | "windows" | "macos" | "linux", rest)) => rest,
            _ => &self.0,
        };
        let seen = |c: char| if is_hidden(c) { '\u{fffd}' } else { c };
        let mut shown: String = text.chars().take(SHOWN).map(seen).collect();
        if text.chars().nth(SHOWN).is_some() {
            shown.push('…');
        }
        shown
    }

    /// The one reading of the text. A name of a known folder is looked at later, since it depends on
    /// the system here whether it is one.
    fn read(&self) -> Result<Said<'_>, NoPlace> {
        let (kind, rest) = self.0.split_once(':').ok_or(NoPlace::Unread)?;
        let unix = |system| {
            let names = unix(rest).ok_or(NoPlace::BadName)?;
            let fits = names.iter().all(|name| is_name(name, system));
            fits.then_some(Said::Unix(system, rest))
                .ok_or(NoPlace::BadName)
        };
        match kind {
            KNOWN => {
                let mut names = rest.split('/');
                let id = names.next().unwrap_or_default();
                let known = Known::ALL.into_iter().find(|known| known.id() == id);
                Ok(Said::Known(known.ok_or(NoPlace::Unread)?, names.collect()))
            }
            "windows" => {
                let path = windows(rest).ok_or(NoPlace::BadName)?;
                let fits = path.names.iter().all(|name| is_name(name, System::Windows));
                fits.then_some(Said::Windows(path)).ok_or(NoPlace::BadName)
            }
            "macos" => unix(System::MacOs),
            "linux" => unix(System::Linux),
            URI if is_own(rest) => Ok(Said::Uri(rest)),
            _ => Err(NoPlace::Unread),
        }
    }
}

impl From<String> for Place {
    fn from(text: String) -> Place {
        Place(text)
    }
}

/// Takes a path of Windows apart: `D:\` or `\\server\share`, and names behind it. Anything else is
/// `None`, also where Windows makes a path of it: `D:x`, `\x`, every `/`, and what starts with `\\?\`
/// or `\\.\`, whose server would have the name `?` or `.`.
fn windows(path: &str) -> Option<Windows<'_>> {
    if path.contains('/') {
        return None;
    }
    let (root, rest) = if let Some(path) = path.strip_prefix(r"\\") {
        let (server, path) = path.split_once('\\')?;
        let (share, rest) = path.split_once('\\').unwrap_or((path, ""));
        if !is_server(server) || !is_name(share, System::Windows) {
            return None;
        }
        (Root::Share { server, share }, rest)
    } else {
        let drive = path.chars().next().filter(char::is_ascii_alphabetic)?;
        (Root::Drive(drive), path[1..].strip_prefix(r":\")?)
    };
    Some(Windows {
        root,
        names: names(rest, '\\'),
    })
}

/// The names of a path of macOS or Linux, which starts at its root.
fn unix(path: &str) -> Option<Vec<&str>> {
    path.strip_prefix('/').map(|rest| names(rest, '/'))
}

/// The names of `path`, which is what is behind a root. One `between` at the end is no name.
fn names(path: &str, between: char) -> Vec<&str> {
    if path.is_empty() {
        return Vec::new();
    }
    let path = path.strip_suffix(between).unwrap_or(path);
    path.split(between).collect()
}

impl fmt::Display for Windows<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.root {
            Root::Drive(drive) => write!(f, r"{drive}:\")?,
            Root::Share { server, share } => write!(f, r"\\{server}\{share}\")?,
        }
        f.write_str(&self.names.join(r"\"))
    }
}

impl Root<'_> {
    fn is(&self, other: &Root<'_>) -> bool {
        match (self, other) {
            (Root::Drive(one), Root::Drive(other)) => one.eq_ignore_ascii_case(other),
            (
                Root::Share { server, share },
                Root::Share {
                    server: other,
                    share: its,
                },
            ) => is_alike(server, other) && is_alike(share, its),
            _ => false,
        }
    }
}

/// The names from `folder` to `path`, when it is in there or is it, as `system` compares them.
fn names_below<'a>(path: &'a str, folder: &str, system: System) -> Option<Vec<&'a str>> {
    let (path, folder, same): (_, _, fn(&str, &str) -> bool) = if system == System::Windows {
        let (path, folder) = (windows(path)?, windows(folder)?);
        if !path.root.is(&folder.root) {
            return None;
        }
        (path.names, folder.names, is_alike)
    } else {
        (unix(path)?, unix(folder)?, |one, other| one == other)
    };
    let (front, below) = path.split_at_checked(folder.len())?;
    let is_in = front
        .iter()
        .zip(&folder)
        .all(|(one, other)| same(one, other));
    is_in.then(|| below.to_vec())
}

/// Whether Windows takes two names for one: their letters are the same but for their case. A letter
/// that is two in the other case, or that has the other case of another letter, is itself alone, as in
/// the table of NTFS.
fn is_alike(one: &str, other: &str) -> bool {
    fn single(mut cased: impl Iterator<Item = char>, c: char) -> char {
        cased.next().filter(|_| cased.next().is_none()).unwrap_or(c)
    }
    let folded = |c: char| (single(c.to_lowercase(), c), single(c.to_uppercase(), c));
    one.chars().map(folded).eq(other.chars().map(folded))
}

/// Whether `name` is the name of one file or folder on `system`. So one that is joined to a folder
/// leaves it in no case.
pub fn is_name(name: &str, system: System) -> bool {
    let plain = !matches!(name, "" | "." | "..") && !name.contains(['/', '\0']);
    plain
        && (system != System::Windows
            || !(name.contains(|c| {
                matches!(
                    c,
                    '<' | '>' | ':' | '"' | '\\' | '|' | '?' | '*' | '\0'..='\x1f'
                )
            }) || name.ends_with(['.', ' '])
                || is_device(name)))
}

/// Whether Windows takes `name` for a device: what is in front of its first dot, without the spaces
/// at its end, is `CON`, `COM1` or another of these, in any case. `¹`, `²` and `³` are numbers there.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ');
    let is = |device: &&str| stem.eq_ignore_ascii_case(device);
    let port = |port: &str| {
        let number = stem
            .get(..3)
            .filter(|head| head.eq_ignore_ascii_case(port))
            .and_then(|_| stem.get(3..));
        let mut number = number.unwrap_or_default().chars();
        matches!(
            (number.next(), number.next()),
            (Some('1'..='9' | '¹' | '²' | '³'), None)
        )
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(is)
        || port("COM")
        || port("LPT")
}

/// Whether `name` can be that of a server, which the user is asked about: what is shown is all of it.
fn is_server(name: &str) -> bool {
    is_name(name, System::Windows)
        && name.chars().count() <= LONGEST_SERVER
        && !name.contains(is_hidden)
}

/// Whether `c` is not seen where it is shown, or changes how what is beside it is.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Whether `uri` is the address of one of the shell's places, or of a collection: nothing in them, which
/// would be a drive or a file by another way.
fn is_own(uri: &str) -> bool {
    let name = uri
        .strip_prefix("shell://")
        .or_else(|| uri.strip_prefix("collection://"));
    name.is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// The paths are the user's: none is shown.
impl fmt::Debug for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Place")
    }
}

impl fmt::Debug for Spot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Spot::Native(_) => "Native",
            Spot::Uri(_) => "Uri",
        })
    }
}

impl fmt::Debug for Here {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Here")
            .field("system", &self.system)
            .field("folders", &self.folders.len())
            .finish()
    }
}

#[cfg(test)]
mod tests;
