//! What is to be done to make two folders alike (SYNC-02, SYNC-03): what the way chosen says of each
//! row, what the user says otherwise, and the work that comes of both.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::time::SystemTime;

use rf_core::{Entry, EntryKind, Error, ErrorKind, VPath};
use rf_vfs::{CancelToken, Provider};
use serde::{Deserialize, Serialize};

use crate::read::leaves_out;
use crate::tree::{Compared, Found, Row, Side, State};

/// How two folders are made alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The right one gets what is new or newer in the left one, and keeps what it has.
    #[default]
    Update,
    /// The right one becomes what the left one is: what is there alone is deleted.
    Mirror,
    /// Each gets from the other what it lacks and what is newer there. Nothing is deleted.
    Both,
}

/// What is to be done with a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    /// The left item goes to the right side, in the place of the one there.
    ToRight,
    ToLeft,
    DeleteLeft,
    DeleteRight,
    Leave,
    /// Nothing, for the user has to say which of the two is the right one.
    Choose,
}

/// What the user wants of a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    ToRight,
    ToLeft,
    /// To delete it from the one side that has it.
    Delete,
    Leave,
    /// What the way chosen says.
    Planned,
}

/// What can be chosen for a row, or for something below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Offers {
    pub to_right: bool,
    pub to_left: bool,
    pub delete: bool,
}

/// What an item was when the folders were compared, to be known again by. A time before 1970 is left
/// out, for no journal can keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Seen {
    File {
        size: u64,
        modified: Option<SystemTime>,
    },
    Link {
        modified: Option<SystemTime>,
    },
    /// A folder with all that is below it.
    Folder {
        /// The items below it, folders too.
        items: u64,
        /// What their names, kinds, sizes and times come to together ([`mark`]).
        marks: u64,
    },
}

impl Seen {
    /// What `path` of `provider` is now, `entry` being what `stat` says of it. `None` when that cannot be
    /// told: a folder below it does not open, or is another drive.
    ///
    /// # Errors
    ///
    /// [`Error::Cancelled`] once `cancel` is, and nothing else.
    pub fn now(
        provider: &dyn Provider,
        path: &VPath,
        entry: &Entry,
        cancel: &CancelToken,
    ) -> rf_core::Result<Option<Seen>> {
        Seen::look(provider, path, entry, cancel, &mut |_, _| {})
    }

    /// [`Seen::now`], which shows `see` each item below `path` with the folder it is in, also those that
    /// no comparison shows.
    ///
    /// # Errors
    ///
    /// Those of [`Seen::now`].
    pub fn look(
        provider: &dyn Provider,
        path: &VPath,
        entry: &Entry,
        cancel: &CancelToken,
        see: &mut dyn FnMut(&VPath, &Entry),
    ) -> rf_core::Result<Option<Seen>> {
        let mut inside = match entry.kind {
            EntryKind::Dir => Below::default(),
            kind => return Ok(alone(kind, entry.size, entry.modified)),
        };
        let mut waiting = vec![(path.clone(), entry.volume_id)];
        while let Some((folder, volume)) = waiting.pop() {
            let mut told = true;
            let listed = provider.list(&folder, cancel, &mut |batch| {
                for entry in batch {
                    see(&folder, &entry);
                    if leaves_out(&entry.name, false) {
                        continue;
                    }
                    inside.add(&entry.name, entry.kind, entry.size, entry.modified);
                    if entry.kind != EntryKind::Dir {
                        continue;
                    }
                    let away = matches!((volume, entry.volume_id), (Some(a), Some(b)) if a != b);
                    match folder.join(&entry.name) {
                        Ok(path) if !away => waiting.push((path, entry.volume_id)),
                        _ => told = false,
                    }
                }
            });
            match listed {
                Err(error) if error.kind() == ErrorKind::Cancelled => return Err(Error::Cancelled),
                Ok(()) if told => {}
                _ => return Ok(None),
            }
        }
        Ok(Some(inside.seen()))
    }
}

/// What is below a folder, as [`Seen::Folder`] has it.
#[derive(Clone, Copy, Debug, Default)]
struct Below {
    items: u64,
    marks: u64,
}

impl Below {
    /// The items come in any order, so their marks are added up.
    fn add(&mut self, name: &OsStr, kind: EntryKind, size: u64, modified: Option<SystemTime>) {
        self.items += 1;
        self.marks = self.marks.wrapping_add(mark(name, kind, size, modified));
    }

    fn seen(self) -> Seen {
        let Below { items, marks } = self;
        Seen::Folder { items, marks }
    }
}

/// A number of an item that is another one once the item is: the same in every run of the app, for the
/// journal keeps it (FNV-1a, whose last bits are mixed so that the sum of several tells them apart).
fn mark(name: &OsStr, kind: EntryKind, size: u64, modified: Option<SystemTime>) -> u64 {
    let mut mark = 0xcbf2_9ce4_8422_2325_u64;
    let mut take = |bytes: &[u8]| {
        for byte in bytes {
            mark = (mark ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    take(name.as_encoded_bytes());
    // The time of a folder is another one with each item that comes or goes, which have marks themselves.
    match kind {
        EntryKind::Dir => take(b"/"),
        EntryKind::Symlink => take(b"/link"),
        EntryKind::File | EntryKind::Other => {
            take(b"/file");
            take(&size.to_le_bytes());
        }
    }
    let since = kept(modified).filter(|_| kind != EntryKind::Dir);
    let since = since.and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    if let Some(since) = since {
        take(&since.as_nanos().to_le_bytes());
    }
    mark = (mark ^ (mark >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mark = (mark ^ (mark >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mark ^ (mark >> 31)
}

/// What a file or a link is seen to be; `None` for anything else.
fn alone(kind: EntryKind, size: u64, modified: Option<SystemTime>) -> Option<Seen> {
    let modified = kept(modified);
    match kind {
        EntryKind::File => Some(Seen::File { size, modified }),
        EntryKind::Symlink => Some(Seen::Link { modified }),
        _ => None,
    }
}

fn kept(time: Option<SystemTime>) -> Option<SystemTime> {
    time.filter(|time| *time >= SystemTime::UNIX_EPOCH)
}

/// A folder to make, for some of what is in the one it is made after.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub from: VPath,
    pub to: VPath,
}

/// Something to copy: a file, a link or a folder with all that is below it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub from: VPath,
    pub to: VPath,
    /// What is at `to` and gives up its place. `None`: nothing was there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<Seen>,
}

/// Something to delete, a folder with all that is below it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delete {
    pub path: VPath,
    pub seen: Seen,
}

/// What a job has to do, in this order. The journal of the jobs keeps it, so its serialized shape is
/// part of the format on the disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// The folders to make, each after the one it is in: those that only some of what is below them
    /// goes to.
    pub folders: Vec<Folder>,
    pub copies: Vec<Copy>,
    pub deletes: Vec<Delete>,
}

impl Work {
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.copies.is_empty() && self.deletes.is_empty()
    }
}

/// So many items.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sum {
    /// Files and links.
    pub files: u64,
    pub folders: u64,
    /// What the files are long together.
    pub bytes: u64,
}

impl Sum {
    fn add(&mut self, found: &Found) {
        if found.kind == EntryKind::Dir {
            self.folders += 1;
        } else {
            self.files += 1;
            self.bytes += bytes_of(found);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.files == 0 && self.folders == 0
    }

    pub fn items(&self) -> u64 {
        self.files + self.folders
    }
}

/// What a plan does, in numbers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    pub to_right: Sum,
    pub to_left: Sum,
    /// So many of the files that go there have one in their place already.
    pub replaced_right: u64,
    pub replaced_left: u64,
    pub deleted_left: Sum,
    pub deleted_right: Sum,
    /// What the user has to choose for.
    pub to_choose: u64,
    /// What nothing can be done about.
    pub troubles: u64,
}

impl Sums {
    pub fn deletes(&self) -> u64 {
        self.deleted_left.items() + self.deleted_right.items()
    }

    /// Whether there is nothing to do.
    pub fn is_empty(&self) -> bool {
        self.to_right.is_empty() && self.to_left.is_empty() && self.deletes() == 0
    }
}

/// What is to be done with each row of a comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    mode: Mode,
    acts: Vec<Act>,
}

impl Plan {
    /// What `mode` says of every row.
    pub fn of(compared: &Compared, mode: Mode) -> Plan {
        let mut plan = Plan {
            mode,
            acts: compared.rows.iter().map(|row| planned(row, mode)).collect(),
        };
        plan.keep_what_holds_something(&compared.rows, 0);
        plan
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// What is done with the row `at`. Of a folder that both sides have it is [`Act::Leave`]: what is
    /// below it is planned row by row.
    pub fn act(&self, at: usize) -> Act {
        self.acts.get(at).copied().unwrap_or(Act::Leave)
    }

    /// What can be chosen for the row `at` and what is below it.
    pub fn offers(&self, compared: &Compared, at: usize) -> Offers {
        let Some(row) = compared.rows.get(at) else {
            return Offers::default();
        };
        let mut offers = Offers {
            // Of a folder of both sides it would be unclear what of it goes.
            delete: chosen(row, Choice::Delete, self.mode).is_some(),
            ..Offers::default()
        };
        for row in &compared.rows[at..row.end] {
            offers.to_right |= chosen(row, Choice::ToRight, self.mode).is_some();
            offers.to_left |= chosen(row, Choice::ToLeft, self.mode).is_some();
            if offers.to_right && offers.to_left {
                break;
            }
        }
        offers
    }

    /// Does what the user wants with the row `at` and with all that is below it; where that cannot be
    /// done it stays as it is.
    ///
    /// A folder that one side alone has goes along with what is below it: it is made for what is copied
    /// from it, and it stays for what stays in it.
    pub fn choose(&mut self, compared: &Compared, at: usize, choice: Choice) {
        let Some(top) = compared.rows.get(at) else {
            return;
        };
        if choice == Choice::Delete && chosen(top, choice, self.mode).is_none() {
            return;
        }
        for (row, act) in compared.rows[at..top.end].iter().zip(&mut self.acts[at..]) {
            if let Some(chosen) = chosen(row, choice, self.mode) {
                *act = chosen;
            }
        }
        self.keep_what_holds_something(&compared.rows[..top.end], at);
        let act = self.acts[at];
        let mut above = top.parent;
        while let Some(folder) = above {
            let row = &compared.rows[folder];
            if matches!(row.state, State::OnlyLeft | State::OnlyRight) {
                let own = &mut self.acts[folder];
                match act {
                    Act::ToRight | Act::ToLeft => *own = act,
                    _ if matches!(own, Act::DeleteLeft | Act::DeleteRight) && *own != act => {
                        *own = Act::Leave;
                    }
                    _ => {}
                }
            }
            above = row.parent;
        }
    }

    /// Does what the user chose in `then`, the plan of the earlier comparison `was` of the same folders by
    /// the same mode, with what is as it was then. What was left alone stays so whatever it is now, and so
    /// does what is new in a folder that was. Gives how many choices came to nothing, for the item is
    /// another one beside the other side by now.
    pub fn choose_as(&mut self, compared: &Compared, was: &Compared, then: &Plan) -> usize {
        let usual = Plan::of(was, then.mode);
        if usual == *then {
            return 0;
        }
        let places = was.rows.iter().enumerate();
        let places = places.map(|(at, row)| ((row.parent, row.name.as_os_str()), at));
        let places: HashMap<(Option<usize>, &OsStr), usize> = places.collect();
        // Of each row the one it was, and what becomes of new ones in it once the user chose for it.
        let mut before: Vec<Option<usize>> = Vec::with_capacity(compared.rows.len());
        let mut inside: Vec<Option<Act>> = Vec::with_capacity(compared.rows.len());
        let mut lost = 0;
        for (at, row) in compared.rows.iter().enumerate() {
            let folder = row.parent.map(|folder| before[folder]);
            let old = match folder {
                None => places.get(&(None, row.name.as_os_str())),
                Some(folder) => {
                    folder.and_then(|folder| places.get(&(Some(folder), row.name.as_os_str())))
                }
            };
            let old = old.copied();
            before.push(old);
            let known = old.map(|old| (&was.rows[old], then.acts[old], usual.acts[old]));
            let act = match known {
                Some((_, act, usual)) if act == usual => None,
                Some((_, Act::Leave, _)) => Some(Act::Leave),
                Some((old, act, _)) => {
                    let as_it_was = row.trouble.is_none()
                        && (row.state, row.is_dir()) == (old.state, old.is_dir());
                    lost += usize::from(!as_it_was && row.state != State::Same);
                    as_it_was.then_some(act)
                }
                None => row.parent.and_then(|folder| inside[folder]),
            };
            inside.push(act.filter(|_| row.is_dir()).map(|act| match act {
                Act::ToRight | Act::ToLeft => act,
                // It was not there to be looked at.
                _ => Act::Leave,
            }));
            if let Some(act) = act {
                self.acts[at] = act;
            }
        }
        self.settle(&compared.rows);
        lost
    }

    /// Makes each folder that one side alone has go where something in it goes, and stay for what stays
    /// in it.
    fn settle(&mut self, rows: &[Row]) {
        for at in (0..rows.len()).rev() {
            let Some(folder) = rows[at].parent else {
                continue;
            };
            if !matches!(rows[folder].state, State::OnlyLeft | State::OnlyRight) {
                continue;
            }
            let own = self.acts[folder];
            match self.acts[at] {
                act @ (Act::ToRight | Act::ToLeft) => self.acts[folder] = act,
                act if matches!(own, Act::DeleteLeft | Act::DeleteRight) && act != own => {
                    self.acts[folder] = Act::Leave;
                }
                _ => {}
            }
        }
    }

    /// Leaves each folder from the row `from` on that was to be deleted while something in it stays.
    fn keep_what_holds_something(&mut self, rows: &[Row], from: usize) {
        for at in (from..rows.len()).rev() {
            let Some(folder) = rows[at].parent.filter(|&folder| folder >= from) else {
                continue;
            };
            let own = self.acts[folder];
            if matches!(own, Act::DeleteLeft | Act::DeleteRight) && self.acts[at] != own {
                self.acts[folder] = Act::Leave;
            }
        }
    }

    pub fn sums(&self, compared: &Compared) -> Sums {
        let mut sums = Sums::default();
        for (row, act) in compared.rows.iter().zip(&self.acts) {
            sums.troubles += u64::from(row.trouble.is_some());
            let (sum, found) = match act {
                Act::ToRight => (&mut sums.to_right, &row.left),
                Act::ToLeft => (&mut sums.to_left, &row.right),
                Act::DeleteLeft => (&mut sums.deleted_left, &row.left),
                Act::DeleteRight => (&mut sums.deleted_right, &row.right),
                Act::Leave => continue,
                Act::Choose => {
                    sums.to_choose += 1;
                    continue;
                }
            };
            if let Some(found) = found {
                sum.add(found);
            }
            let replaces = u64::from(row.left.is_some() && row.right.is_some());
            match act {
                Act::ToRight => sums.replaced_right += replaces,
                Act::ToLeft => sums.replaced_left += replaces,
                _ => {}
            }
        }
        sums
    }

    /// What a job has to do. A folder that goes, or is deleted, with everything below it is one item.
    pub fn work(&self, compared: &Compared) -> Work {
        let whole = self.whole(compared);
        let mut work = Work::default();
        // The folders on the way to the row, on both sides.
        let mut above: Vec<(usize, [VPath; 2])> = Vec::new();
        let mut at = 0;
        while let Some(row) = compared.rows.get(at) {
            while above.last().is_some_and(|(end, _)| at >= *end) {
                above.pop();
            }
            let act = self.acts[at];
            let paths = [Side::Left, Side::Right].map(|side| {
                let place = usize::from(side == Side::Right);
                let folder = above.last().map(|(_, folder)| &folder[place]);
                let folder = folder.unwrap_or_else(|| compared.root(side));
                folder.join(row.name_on(side)).ok()
            });
            let [Some(left), Some(right)] = paths else {
                at = row.end;
                continue;
            };
            let dir = row.is_dir();
            let below = &compared.rows[at..row.end];
            if dir && (act == Act::Leave || !whole[at]) {
                let (from, to) = match act {
                    Act::ToLeft => (&right, &left),
                    _ => (&left, &right),
                };
                if matches!(act, Act::ToRight | Act::ToLeft) {
                    let (from, to) = (from.clone(), to.clone());
                    work.folders.push(Folder { from, to });
                }
                above.push((row.end, [left, right]));
                at += 1;
                continue;
            }
            match act {
                Act::ToRight => work.copies.push(copy(row, Side::Left, left, right)),
                Act::ToLeft => work.copies.push(copy(row, Side::Right, right, left)),
                Act::DeleteLeft => work.deletes.extend(delete(below, Side::Left, left)),
                Act::DeleteRight => work.deletes.extend(delete(below, Side::Right, right)),
                Act::Leave | Act::Choose => {}
            }
            at = row.end;
        }
        work
    }

    /// Of each row whether everything below it is done with as it is itself.
    fn whole(&self, compared: &Compared) -> Vec<bool> {
        let mut whole = vec![true; compared.rows.len()];
        for (at, row) in compared.rows.iter().enumerate().rev() {
            if let Some(folder) = row.parent
                && (!whole[at] || self.acts[at] != self.acts[folder])
            {
                whole[folder] = false;
            }
        }
        whole
    }
}

/// What `mode` says of `row`.
fn planned(row: &Row, mode: Mode) -> Act {
    if row.trouble.is_some() {
        return Act::Leave;
    }
    match (row.state, mode) {
        (State::OnlyLeft | State::LeftNewer, _)
        | (State::Differs, Mode::Update | Mode::Mirror)
        | (State::RightNewer, Mode::Mirror) => Act::ToRight,
        (State::OnlyRight | State::RightNewer, Mode::Both) => Act::ToLeft,
        (State::OnlyRight, Mode::Mirror) => Act::DeleteRight,
        (State::Differs, Mode::Both) => Act::Choose,
        (State::Same, _) | (State::OnlyRight | State::RightNewer, Mode::Update) => Act::Leave,
    }
}

/// What `choice` makes of `row`; `None` when it cannot be done there.
fn chosen(row: &Row, choice: Choice, mode: Mode) -> Option<Act> {
    if row.trouble.is_some() || row.state == State::Same {
        return None;
    }
    match (choice, row.state) {
        (Choice::Planned, _) => Some(planned(row, mode)),
        (Choice::Leave, _) => Some(Act::Leave),
        (Choice::ToRight, State::OnlyRight) | (Choice::ToLeft, State::OnlyLeft) => None,
        (Choice::ToRight, _) => Some(Act::ToRight),
        (Choice::ToLeft, _) => Some(Act::ToLeft),
        (Choice::Delete, State::OnlyLeft) => Some(Act::DeleteLeft),
        (Choice::Delete, State::OnlyRight) => Some(Act::DeleteRight),
        (Choice::Delete, _) => None,
    }
}

/// The item `row` of `side`, to be copied with what is below it.
fn copy(row: &Row, side: Side, from: VPath, to: VPath) -> Copy {
    let there = row.side(side.other());
    let over = there.and_then(|found| alone(found.kind, found.size, found.modified));
    Copy { from, to, over }
}

fn delete(below: &[Row], side: Side, path: VPath) -> Option<Delete> {
    let (top, below) = below.split_first()?;
    let found = top.side(side)?;
    let seen = if found.kind == EntryKind::Dir {
        let mut inside = Below::default();
        for row in below {
            if let Some(found) = row.side(side) {
                let name = row.name_on(side);
                inside.add(name, found.kind, found.size, found.modified);
            }
        }
        inside.seen()
    } else {
        alone(found.kind, found.size, found.modified)?
    };
    Some(Delete { path, seen })
}

fn bytes_of(found: &Found) -> u64 {
    if found.kind == EntryKind::File {
        found.size
    } else {
        0
    }
}
