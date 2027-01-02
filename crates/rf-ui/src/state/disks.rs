//! Disks that come and go while the app runs (NAV-16). A child of [`state`](super), so these methods see
//! the fields of [`AppState`].
//!
//! The controller hands over what a look at the drives found ([`AppState::places_found`]). That happens by
//! itself, while the user is at something else, so that nothing closes for it: the folders that are open in
//! the sidebar and in the picker stay so, and the keys stay on their row, or on the one in its place.
//!
//! **Which disk.** A path is not a disk: the next stick gets the letter, or the folder, of the last. So each
//! disk has a number of its own from when it came ([`DiskHere`]), and a menu, a button or a notice that was
//! for one does nothing once another is in its place, or none.
//!
//! **A disk that went** without 꺼내기 leaves what it leaves after one ([`AppState::ejected`]): the tabs that
//! showed a folder of it show the home folder, in both panes and behind the others, without a word. What was
//! to go there has no target any more: where the disk was there may be a folder of the system's own disk. Who
//! shows a folder of a server that drops is told ([`AppState::found_existing`]): nobody took that away.
//!
//! **A disk that came** is said in the window in use ([`AppState::disks_came`]), as its row may be below what
//! the sidebar shows.

use rf_core::VPath;
use rf_vfs::ShellPlace;

use super::{AppState, Effect, SideRow, ToastAction, is_on};
use crate::places::{FoundPlaces, Place, PlaceKind};
use crate::words;

/// A disk that is there: where, and its number, which no other disk has had that was there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskHere {
    root: VPath,
    number: u64,
}

/// What [`AppState`] keeps of the disks.
#[derive(Clone, Debug, Default)]
pub(super) struct Disks {
    here: Vec<DiskHere>,
    /// The number of the disk that came last.
    last: u64,
    /// What the menu of a pane is for, from when it opened until something is chosen in it.
    menu: Option<MenuOf>,
    /// The lists of many places are older than the drives: the end of an eject is waited for.
    lists_wait: bool,
    /// The top folders of volumes that went in an eject under way. The system brings them back when it could
    /// not let the whole disk go: they are no new ones then.
    lent: Vec<VPath>,
}

/// What a menu of a pane opened for.
#[derive(Clone, Debug)]
struct MenuOf {
    side: usize,
    folder: VPath,
    /// The disk that the folder was on.
    disk: Option<u64>,
    /// The drives that were chosen, in 내 PC.
    chosen: Vec<DiskHere>,
}

/// The top folders of the drives among `places`.
fn drives_of(places: &[Place]) -> Vec<VPath> {
    let drives = places.iter().filter(|place| place.kind == PlaceKind::Drive);
    drives.map(|place| place.path.clone()).collect()
}

impl AppState {
    /// Makes `places` (the well-known folders, then the others in their order: 내 PC, the
    /// drives and 휴지통, [`crate::places::shell_places`]) the roots of the folder tree, and of the picker's
    /// when a picker is open (without the places of the shell, which take no items). The first ones start
    /// the trees, closed; later ones leave open what is open below a place that stays. The well-known
    /// folders are the favorites the sidebar lists until the user edits the list; after that the user's own
    /// come in their place. A tab that shows 내 PC lists the drives again when something of them is new, and
    /// when they are others now, so does one that shows a collection or the list of a label. The places take
    /// their names in the language of the moment as they come: a worker may have found them before it
    /// changed (I18N-01).
    pub fn set_places(&mut self, places: &[Place]) -> Vec<Effect> {
        self.take_places(places, &[], &[])
    }

    /// [`AppState::set_places`] with what a look at the drives found, which knows what came and went since
    /// the one before: the tabs leave what was pulled out, and those that stand on a folder of a disk that is
    /// there again list it.
    pub fn places_found(&mut self, found: &FoundPlaces) -> Vec<Effect> {
        self.take_places(&found.all, &found.came, &found.pulled)
    }

    fn take_places(&mut self, places: &[Place], came: &[VPath], pulled: &[VPath]) -> Vec<Effect> {
        let mut places = places.to_vec();
        places.iter_mut().for_each(Place::relabel);
        let (known, others): (Vec<Place>, Vec<Place>) = places
            .into_iter()
            .partition(|place| place.kind.is_favorite());
        self.kept.known = known;
        let found = others.into_iter().filter(|place| place.kind.is_found());
        let new = self.places_with(found.collect());
        let root = |place: &Place| (place.label.clone(), place.path.clone(), place.kind);
        let same_roots = new.iter().map(root).eq(self.places.iter().map(root));
        let (first, same) = (self.places.is_empty(), new == self.places);
        let (was, now) = (drives_of(&self.places), drives_of(&new));
        let is_new = |root: &&VPath| !was.contains(root) || came.contains(root);
        let new_drives: Vec<VPath> = now.iter().filter(is_new).cloned().collect();
        let others = !new_drives.is_empty() || was.iter().any(|root| !now.contains(root));

        let waits = !self.ejecting().is_empty();
        // Those that came back are known again, and those that an eject took are gone.
        let lent = |root: &VPath| !was.contains(root) && (waits || now.contains(root));
        self.kept.disks.lent.retain(lent);
        let mut effects = self.leave_disks(pulled);
        self.number_disks(now, came);
        self.places = new;
        if first {
            effects.extend(self.reroot_places());
        } else if !same_roots {
            effects.extend(self.follow_places());
            if self.shown_picker().is_some() {
                let roots = super::pick::pick_roots(&self.places);
                effects.extend(self.with_pick_tree(|tree| tree.change_roots(roots)));
            }
        }
        if !same {
            effects.extend(self.relist_shell(ShellPlace::Computer));
        }
        if others && !first {
            effects.extend(self.relist(|tab| is_on(tab.location(), &new_drives)));
            // A recent folder or a favorite may be there now, or no more.
            effects.extend(self.look_at_folders());
            self.kept.disks.lists_wait = true;
        }
        // So may an item of a list of many places. Nothing asks a disk that is being ejected for it.
        if self.kept.disks.lists_wait && self.ejecting().is_empty() {
            self.kept.disks.lists_wait = false;
            effects.extend(self.relist_gathered());
        }
        effects
    }

    /// Gives a number to each drive of `roots` that has none, or that is among `came`.
    fn number_disks(&mut self, roots: Vec<VPath>, came: &[VPath]) {
        let before = std::mem::take(&mut self.kept.disks.here);
        for root in roots {
            let known = before.iter().find(|disk| disk.root == root);
            let number = match known {
                Some(disk) if !came.contains(&root) => disk.number,
                _ => {
                    self.kept.disks.last += 1;
                    self.kept.disks.last
                }
            };
            self.kept.disks.here.push(DiskHere { root, number });
        }
    }

    /// The disks with the top folders `pulled` are there no more: nothing stands on them, or is to go there.
    fn leave_disks(&mut self, pulled: &[VPath]) -> Vec<Effect> {
        if pulled.is_empty() {
            return Vec::new();
        }
        let lent = pulled.iter().filter(|root| self.is_being_ejected(root));
        let lent: Vec<VPath> = lent.cloned().collect();
        self.kept.disks.lent.extend(lent);
        let effects = self.ejected(pulled);
        let went = |path: &VPath| is_on(path, pulled);
        let cursor = self.tree_cursor_row();
        for tree in &mut self.trees {
            // The folder of its pane is another now, which the tree looks for next.
            if tree.target().is_some_and(went) {
                tree.lose_target();
            }
            // A favorite stays, and the folder that the disk was mounted in, whose folders are gone.
            tree.close_folders(went);
        }
        self.pick_tree.close_folders(went);
        self.keep_tree_cursor(cursor);
        if let Some(picker) = self.picker_mut()
            && picker.target.as_ref().is_some_and(went)
        {
            picker.lose_target();
            self.pick_tree.lose_target();
        }
        let asked = self.asked_drop.as_ref();
        if asked.is_some_and(|asked| went(&asked.folder) || asked.sources.iter().any(went)) {
            self.asked_drop = None;
        }
        effects
    }

    /// Where a tab goes whose folder `path` went, when its drive did: home, as after 꺼내기, and not to
    /// `left`, the nearest folder that is left, which is the one that drives are mounted in. `None` when the
    /// drive is there.
    pub(super) fn home_from_gone_disk(&self, path: &VPath, left: Option<&VPath>) -> Option<VPath> {
        let drive = &self.disk_at(path)?.root;
        let there = left.is_some_and(|left| is_on(left, std::slice::from_ref(drive)));
        self.home.clone().filter(|_| !there)
    }

    /// Whether `path` is on a disk that the user plugs in and pulls out, and who did so knows why it is gone.
    /// A server drops by itself.
    pub(super) fn is_on_plugged_in(&self, path: &VPath) -> bool {
        let root = self.disk_at(path).map(|disk| &disk.root);
        let mut places = self.places.iter();
        places.any(|place| {
            place.kind == PlaceKind::Drive && Some(&place.path) == root && place.is_plugged_in()
        })
    }

    /// The disk that `path` is on: of the drives that hold it, the one mounted deepest.
    fn disk_at(&self, path: &VPath) -> Option<&DiskHere> {
        let holds = |disk: &&DiskHere| is_on(path, std::slice::from_ref(&disk.root));
        let depth = |disk: &&DiskHere| {
            let root = disk.root.as_local();
            root.map_or(0, |root| root.components().count())
        };
        self.kept.disks.here.iter().filter(holds).max_by_key(depth)
    }

    fn disk_number(&self, path: &VPath) -> Option<u64> {
        self.disk_at(path).map(|disk| disk.number)
    }

    /// The disk that `row` of the sidebar is on. What is chosen in the menu that opened for the row is never
    /// for another ([`AppState::is_replaced`]). A favorite is its folder, whatever disk is there.
    pub fn disk_of_row(&self, row: &SideRow) -> Option<DiskHere> {
        match row {
            SideRow::Place(path) => self.disk_at(path).cloned(),
            SideRow::Favorite { .. } => None,
        }
    }

    /// Whether another disk is where `disk` was.
    pub fn is_replaced(&self, disk: &DiskHere) -> bool {
        let mut here = self.kept.disks.here.iter();
        here.any(|now| now.root == disk.root && now.number != disk.number)
    }

    /// The drives of 내 PC that are chosen in pane `side`.
    fn chosen_disks(&self, side: usize) -> Vec<DiskHere> {
        let chosen = self.chosen_drives(side);
        let here = chosen
            .into_iter()
            .filter_map(|drive| self.disk_at(&drive.path));
        here.cloned().collect()
    }

    /// The menu of the items of pane `side`, or of its folder, is about to show.
    pub fn pane_menu_opens(&mut self, side: usize) {
        let folder = self.tab(side).location().clone();
        self.kept.disks.menu = Some(MenuOf {
            side,
            disk: self.disk_number(&folder),
            chosen: self.chosen_disks(side),
            folder,
        });
    }

    /// Whether what is chosen in the menu of pane `side` is for what the menu opened for. It is not once the
    /// disk of that is gone: the pane shows the home folder by then, or another disk has the same row.
    pub fn pane_menu_holds(&mut self, side: usize) -> bool {
        let Some(menu) = self.kept.disks.menu.take().filter(|menu| menu.side == side) else {
            return true;
        };
        let here = self.disk_number(self.tab(side).location());
        let chosen = self.chosen_disks(side);
        here == menu.disk
            && self.disk_number(&menu.folder) == menu.disk
            && chosen.iter().all(|disk| menu.chosen.contains(disk))
    }

    /// The disks with the top folders `came` have just come, and their rows are in the sidebar: the notice
    /// that says so, with a button that opens the disk, or 내 PC for several. One that still shows is for all
    /// of them from now on. Nothing while a window shows over the main one, while the window waits behind the
    /// tray icon, or while another notice has a button or says what is under way: that one matters more.
    pub fn disks_came(&mut self, came: &[VPath]) -> Vec<Effect> {
        let said = match &self.toast {
            Some((_, ToastAction::OpenDisks(disks))) => disks.clone(),
            Some(_) => return Vec::new(),
            None => Vec::new(),
        };
        let notes = self.update_note.is_some()
            || self.checking_note().is_some()
            || self.archives.is_looking();
        if self.modal.is_some() || self.quitting || self.background || notes {
            return Vec::new();
        }
        let is_new = |root: &VPath| came.contains(root) && !self.kept.disks.lent.contains(root);
        let told = |disk: &&DiskHere| is_new(&disk.root) || said.contains(disk);
        let disks: Vec<DiskHere> = self.kept.disks.here.iter().filter(told).cloned().collect();
        if !disks.iter().any(|disk| is_new(&disk.root)) {
            return Vec::new();
        }
        let is_one = |place: &&Place| {
            place.kind == PlaceKind::Drive && disks.iter().any(|disk| disk.root == place.path)
        };
        let names = self.places.iter().filter(is_one);
        let names: Vec<&str> = names.map(|place| place.label.as_str()).collect();
        let text = words::disks_came(&names.join(", "));
        vec![self.toast(text, Some(ToastAction::OpenDisks(disks)))]
    }

    /// Whether one of `disks` is still there.
    pub(super) fn has_one_of(&self, disks: &[DiskHere]) -> bool {
        disks.iter().any(|disk| self.kept.disks.here.contains(disk))
    }

    /// The button of the notice of `disks`: the active pane shows the one, or 내 PC for several.
    pub(super) fn open_disks(&mut self, disks: &[DiskHere]) -> Vec<Effect> {
        if !self.has_one_of(disks) {
            return vec![Effect::Notice(words::drive_gone().to_owned())];
        }
        match disks {
            [disk] => self.go_to(disk.root.clone()),
            _ => self.go_to(ShellPlace::Computer.path()),
        }
    }
}
