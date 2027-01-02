//! The picture, the tree and what the window does with both, over folders in memory: the worker's errands
//! are run on the spot, each when the test says so.

use std::ffi::{OsStr, OsString};
use std::sync::Arc;
use std::time::Duration;

use rf_core::{Attributes, EntryKind, ErrorKind, VPath, VolumeId};
use rf_platform::DiskSpace;
use rf_vfs::{CancelToken, Vfs};

use super::items::{Largest, look};
use super::tree::{Growing, Tree, grow, grow_to};
use super::*;
use crate::counting::Sum;
use crate::counting::desk::Desk;
use crate::counting::tests::{Memory, at, delete_all_but, desk_of, real_folders, sum, vfs_of};
use crate::i18n::{Lang, speaking};
use crate::light::hue::Hue;
use crate::properties::{MeasureItem, MeasureRequest, measure};
use crate::stickers::tests::measure::Times;
use crate::words;

/// Nothing is told on the way.
const NEVER: Duration = Duration::from_secs(3600);

// --- The picture --------------------------------------------------------------------------------

/// Numbers that look like any, the same in each run.
struct Numbers(u64);

impl Numbers {
    /// One below `end`.
    fn below(&mut self, end: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (mixed ^ (mixed >> 31)) % end
    }
}

/// Boards of all sorts: the sizes, what is beyond them, and the box.
fn boards() -> Vec<(Vec<u64>, u64, f32, f32)> {
    let mut numbers = Numbers(7);
    let mut boards: Vec<(Vec<u64>, u64, f32, f32)> = vec![
        (vec![5], 0, 300.0, 200.0),
        (vec![0, 0, 9, 0], 0, 300.0, 200.0),
        (vec![1 << 50, 1, 1, 0], 0, 640.0, 480.0),
        (vec![u64::MAX; 100], u64::MAX, 640.0, 480.0),
        (vec![1; 500], 0, 1.5, 900.0),
        (vec![], 8, 300.0, 200.0),
    ];
    while boards.len() < 200 {
        let most = 1 << (1 + numbers.below(40));
        let items = 1 + numbers.below(if boards.len() % 3 == 0 { 400 } else { 20 });
        let mut sizes: Vec<u64> = (0..items).map(|_| numbers.below(most)).collect();
        if boards.len() % 7 == 0 {
            sizes[0] = most * 1000;
        }
        if sizes.iter().all(|size| *size == 0) {
            continue;
        }
        let beyond = if boards.len() % 5 == 0 { most } else { 0 };
        let mut side = || f32::from(u16::try_from(40 + numbers.below(1200)).expect("small"));
        let (width, height) = (side(), side());
        boards.push((sizes, beyond, width, height));
    }
    boards
}

fn area(tile: &Tile) -> f64 {
    f64::from(tile.width) * f64::from(tile.height)
}

#[test]
fn the_tiles_fill_the_box_and_never_overlap() {
    // What an edge may be off by: the last digits of it.
    const SMALL: f32 = 0.001;
    for (sizes, beyond, width, height) in boards() {
        let tiles = tiles::tiles(&sizes, beyond, width, height);
        let board = format!("{} of {width}x{height}: {tiles:?}", sizes.len());
        for tile in &tiles {
            assert!(tile.width >= 0.0 && tile.height >= 0.0, "{board}");
            assert!(tile.x >= 0.0 && tile.y >= 0.0, "{board}");
            assert!(tile.x + tile.width <= width + SMALL, "{board}");
            assert!(tile.y + tile.height <= height + SMALL, "{board}");
        }
        for (at, one) in tiles.iter().enumerate() {
            for other in &tiles[..at] {
                let across = (one.x + one.width).min(other.x + other.width) - one.x.max(other.x);
                let down = (one.y + one.height).min(other.y + other.height) - one.y.max(other.y);
                assert!(across <= SMALL || down <= SMALL, "{board}");
            }
        }
        let all: f64 = tiles.iter().map(area).sum();
        let whole = f64::from(width) * f64::from(height);
        assert!((all - whole).abs() <= whole * 1e-4, "{all}: {board}");
    }
}

#[test]
#[expect(clippy::cast_precision_loss, reason = "two in a hundred are let pass")]
fn the_areas_are_as_the_sizes() {
    for (sizes, beyond, width, height) in boards() {
        let tiles = tiles::tiles(&sizes, beyond, width, height);
        let all = sizes.iter().map(|size| *size as f64).sum::<f64>() + beyond as f64;
        let whole = f64::from(width) * f64::from(height);
        let mut shown = 0.0;
        for tile in &tiles {
            let bytes = match tile.item {
                Some(item) => sizes[item] as f64,
                None => all - shown,
            };
            shown += bytes;
            let (is, should) = (area(tile), bytes / all * whole);
            // A tile that nobody can see is as large as its edges can be told.
            let off = (should * 0.02).max(0.1);
            assert!((is - should).abs() <= off, "{is}, not {should}: {tiles:?}");
        }
        assert!((shown - all).abs() <= all * 1e-6, "all are in it");
    }
}

#[test]
fn small_ones_go_into_the_rest() {
    // The largest have tiles, in their order, whatever the order they come in.
    let sizes: Vec<u64> = (1..=100).collect();
    let shown = tiles::tiles(&sizes, 0, 1000.0, 1000.0);
    assert_eq!(shown.len(), MOST_TILES + 1);
    let items: Vec<Option<usize>> = shown.iter().map(|tile| tile.item).collect();
    let largest = (40..100).rev().map(Some).chain([None]);
    assert_eq!(items, largest.collect::<Vec<_>>());

    // One that nobody could hit goes there too, and what is empty is nowhere.
    let shown = tiles::tiles(&[1_000_000, 1, 1, 0], 0, 300.0, 200.0);
    let items: Vec<Option<usize>> = shown.iter().map(|tile| tile.item).collect();
    assert_eq!(items, [Some(0), None]);

    // One alone has its own name, which says more than that there is one more.
    let shown = tiles::tiles(&[1_000_000, 1, 0], 0, 300.0, 200.0);
    let items: Vec<Option<usize>> = shown.iter().map(|tile| tile.item).collect();
    assert_eq!(items, [Some(0), Some(1)]);
    let shown = tiles::tiles(&(1..=61).collect::<Vec<u64>>(), 0, 900.0, 900.0);
    assert_eq!(shown.len(), 61);
    assert!(shown.iter().all(|tile| tile.item.is_some()));
}

#[test]
fn the_same_sizes_give_the_same_picture() {
    for (sizes, beyond, width, height) in boards() {
        let one = tiles::tiles(&sizes, beyond, width, height);
        assert_eq!(one, tiles::tiles(&sizes, beyond, width, height));
    }
    let same = tiles::tiles(&[7; 9], 0, 300.0, 300.0);
    let items: Vec<usize> = same.iter().filter_map(|tile| tile.item).collect();
    assert_eq!(items, (0..9).collect::<Vec<_>>());
    // They are as near to squares as can be.
    assert!(same.iter().all(|tile| (tile.width - 100.0).abs() < 0.01));
}

#[test]
fn where_there_is_no_box_there_are_no_tiles() {
    let none: [Tile; 0] = [];
    for side in [0.0, -5.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(tiles::tiles(&[3, 4], 0, side, 100.0), none);
        assert_eq!(tiles::tiles(&[3, 4], 0, 100.0, side), none);
    }
    assert_eq!(tiles::tiles(&[], 0, 100.0, 100.0), none);
    assert_eq!(tiles::tiles(&[0, 0], 0, 100.0, 100.0), none);
}

// --- The tree -----------------------------------------------------------------------------------

/// The tree of `way`, with no more than `most` folders.
fn tree_to(most: usize, vfs: &Vfs, way: &str) -> Tree {
    let cancel = CancelToken::new();
    let tree = grow_to(most, vfs, &at(way), &cancel, NEVER, &mut |_| {});
    tree.expect("not stopped")
}

fn tree_of(vfs: &Vfs, way: &str) -> Tree {
    tree_to(MOST_FOLDERS, vfs, way)
}

/// The folder that the names of `way` lead to.
fn node_at(tree: &Tree, way: &str) -> Node {
    let names = way.split('/').filter(|name| !name.is_empty());
    let at = names.fold(tree.root(), |at, name| {
        let mut inside = tree.inside(at);
        let next = inside.find(|one| tree.name(*one) == OsStr::new(name));
        next.expect("a folder of this name")
    });
    tree.node(at)
}

/// The names of the folders right in the one that was counted.
fn names_at_the_top(tree: &Tree) -> Vec<&OsStr> {
    let mut names: Vec<&OsStr> = tree.inside(tree.root()).map(|at| tree.name(at)).collect();
    names.sort();
    names
}

#[test]
fn a_folder_has_the_color_of_what_fills_it() {
    let (vfs, _) = vfs_of(Memory::of(&[
        ("top/films/one.mkv", 900),
        ("top/films/notes.txt", 20),
        ("top/work/a.rs", 5),
        ("top/work/b.rs", 5),
        ("top/work/pictures/c.png", 9),
        ("top/bare/nothing.txt", 0),
        ("top/empty/", 0),
        ("top/song.flac", 100),
    ]));
    let tree = tree_of(&vfs, "top");
    let hue = |way: &str| node_at(&tree, way).hue;
    assert_eq!(hue(""), Hue::Video);
    assert_eq!(hue("films"), Hue::Video);
    // What is further down counts too.
    assert_eq!(hue("work"), Hue::Code);
    assert_eq!(hue("work/pictures"), Hue::Picture);
    // By the bytes, not by how many there are; and where there are none it is a folder.
    assert_eq!(hue("bare"), Hue::Folder);
    assert_eq!(hue("empty"), Hue::Folder);
}

#[test]
fn the_tree_has_each_folder_with_its_sum() {
    let (vfs, _) = vfs_of(Memory::of(&[
        ("top/a.txt", 3),
        ("top/sub/b", 10),
        ("top/sub/deep/c", 5),
        ("top/sub/deep/er/d", 2),
        ("top/sub/other/e", 1),
        ("top/empty/", 0),
        ("top/last/sub/f", 4),
    ]));
    let tree = tree_of(&vfs, "top");
    assert_eq!(tree.len(), 8);
    assert_eq!(names_at_the_top(&tree), ["empty", "last", "sub"]);
    assert_eq!(node_at(&tree, "").sum, sum(25, 6, 7));
    assert_eq!(node_at(&tree, "sub").sum, sum(18, 4, 3));
    assert_eq!(node_at(&tree, "sub/deep").sum, sum(7, 2, 1));
    assert_eq!(node_at(&tree, "last/sub").sum, sum(4, 1, 0));
    assert_eq!(node_at(&tree, "empty").sum, Sum::NONE);
    // For others each folder comes after those below it.
    let sums = tree.sums(&at("other"), 8);
    let place = |way: &str| sums.iter().position(|(folder, _)| *folder == at(way));
    assert_eq!(sums.len(), 8);
    assert_eq!(sums.last(), Some(&(at("other"), sum(25, 6, 7))));
    assert!(place("other/sub/deep") < place("other/sub"), "{sums:?}");
    assert!(place("other/sub/deep/er").is_some());
    // When there are too many it is the upper levels, each of them whole.
    let ways = |most: usize| {
        let sums = tree.sums(&at("top"), most).into_iter();
        let mut ways: Vec<VPath> = sums.map(|(folder, _)| folder).collect();
        ways.sort();
        ways
    };
    assert_eq!(ways(7).len(), 7);
    assert_eq!(ways(6), ["top", "top/empty", "top/last", "top/sub"].map(at));
    assert_eq!(ways(3), [at("top")]);
}

#[test]
fn the_sums_are_those_of_the_properties() {
    let mut memory = Memory::of(&[
        ("top/a.txt", 3),
        ("top/locked/x", 1),
        ("top/sub/b", 10),
        ("top/sub/deep/c", 5),
        ("top/mnt/big", 1000),
        ("top/cloud/d", 70),
        ("top/pipe", 9),
    ]);
    memory.item("top/mnt").volume_id = Some(VolumeId(2));
    memory.item("top/cloud").attributes |= Attributes::OFFLINE;
    memory.item("top/pipe").kind = EntryKind::Other;
    let entry = memory.item("top").clone();
    let (vfs, _) = vfs_of(memory);
    let request = MeasureRequest {
        generation: 1,
        items: vec![MeasureItem {
            path: at("top"),
            entry: Some(entry),
        }],
        single: false,
        online: false,
    };
    let tally = measure(&request, &vfs, &CancelToken::new(), NEVER, &mut |_| {});
    let tally = tally.expect("not stopped");
    let node = node_at(&tree_of(&vfs, "top"), "");
    let Sum {
        bytes,
        files,
        folders,
        unreadable,
        whole,
    } = node.sum;
    assert_eq!(
        (bytes, files, folders),
        (tally.bytes, tally.files, tally.folders)
    );
    assert_eq!(
        (unreadable, node.elsewhere),
        (tally.unreadable, tally.elsewhere)
    );
    assert_eq!((bytes, unreadable, node.online, whole), (18, 2, 1, false));
}

#[test]
fn what_is_left_out_is_told_where_it_is() {
    let mut memory = Memory::of(&[
        ("top/one/cloud/a", 5),
        ("top/one/disk/b", 7),
        ("top/two/locked/c", 1),
        ("top/two/d", 1),
    ]);
    memory.item("top/one/cloud").attributes |= Attributes::OFFLINE;
    memory.item("top/one/disk").volume_id = Some(VolumeId(2));
    let (vfs, _) = vfs_of(memory);
    let tree = tree_of(&vfs, "top");
    let apart = |way: &str| {
        let node = node_at(&tree, way);
        (node.sum.unreadable, node.online, node.elsewhere)
    };
    assert_eq!(apart(""), (2, 1, 1));
    assert_eq!(apart("one"), (1, 1, 1));
    assert_eq!(apart("one/cloud"), (1, 1, 0));
    assert_eq!(apart("two"), (1, 0, 0));
    assert_eq!(apart("two/locked"), (1, 0, 0));
}

#[test]
fn of_too_many_folders_the_upper_levels_stay() {
    let mut files = Vec::new();
    for one in 0..5 {
        for two in 0..4 {
            for three in 0..3 {
                files.push((format!("top/{one}/{two}/{three}/x.rs"), 1));
            }
        }
    }
    let files: Vec<(&str, u64)> = files.iter().map(|(way, size)| (&**way, *size)).collect();
    let (vfs, _) = vfs_of(Memory::of(&files));
    assert_eq!(tree_of(&vfs, "top").len(), 1 + 5 + 20 + 60);

    let tree = tree_to(50, &vfs, "top");
    assert_eq!(tree.len(), 1 + 5 + 20);
    // What is below is counted in all the same.
    assert_eq!(node_at(&tree, "").sum, sum(60, 60, 85));
    for one in 0..5 {
        let node = node_at(&tree, &one.to_string());
        assert_eq!((node.sum, node.closed), (sum(12, 12, 16), false));
        let below = node_at(&tree, &format!("{one}/1"));
        assert_eq!((below.sum, below.closed), (sum(3, 3, 3), true));
        assert_eq!(below.hue, Hue::Code);
    }
    // What is right in the folder is always there.
    let tree = tree_to(2, &vfs, "top");
    assert_eq!(tree.len(), 1 + 5);
    assert!(node_at(&tree, "3").closed);
    assert_eq!(node_at(&tree, "3").sum, sum(12, 12, 16));
    // A folder with nothing in it has nothing that could be counted anew.
    let (vfs, _) = vfs_of(Memory::of(&[("top/a/b/", 0), ("top/c/d", 1)]));
    let tree = tree_to(2, &vfs, "top");
    assert!(node_at(&tree, "a").closed);
    assert!(!node_at(&tree, "c").closed);
}

#[cfg(any(unix, windows))]
#[test]
fn a_name_that_is_no_text_stays_as_it_is() {
    #[cfg(unix)]
    let name = <OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"odd\xff").to_owned();
    #[cfg(windows)]
    let name = <OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[0x6f, 0xd800]);
    let mut memory = Memory::of(&[("top/a/b", 1), ("top/z/y", 2)]);
    let odd = at("top").join(&name).expect("a name");
    memory.put(odd.clone(), EntryKind::Dir, 0);
    memory.put(odd.join("x.zip").expect("a name"), EntryKind::File, 30);
    let mut window = Window::of(memory, "top", false);
    assert!(window.names().contains(&name));
    let row = window.row(&name);
    assert_eq!(row, 0);
    window.act(Do::Enter(row));
    assert_eq!(window.usage.folder(), &odd);
    assert_eq!(window.names(), ["x.zip"]);
    // It is found again too.
    window.act(Do::CountAgain);
    assert_eq!(window.usage.folder(), &odd);
}

/// On a real disk: the tree has them, and says that they could not be read.
#[test]
fn folders_that_go_while_they_are_counted_stay_in_the_tree() {
    let (_dir, top) = real_folders(12);
    let mut kept = None;
    let tree = grow(
        &Vfs::with_local(),
        &top,
        &CancelToken::new(),
        Duration::ZERO,
        &mut |growing| {
            if kept.is_none() && growing.found.files > 0 {
                let inside = growing.items.rows.iter().find(|row| row.sum.bytes > 0);
                let inside = top.join(&inside.expect("a folder").name).expect("a name");
                delete_all_but(&top, &inside);
                kept = Some(inside);
            }
        },
    );
    let tree = tree.expect("not stopped");
    let kept = kept.expect("something was told");
    let root = tree.node(tree.root());
    assert_eq!((root.sum.files, root.sum.unreadable), (3, 11));
    assert!(!root.sum.whole);
    for at in tree.inside(tree.root()) {
        let sum = tree.node(at).sum;
        let is_kept = Some(tree.name(at)) == kept.file_name();
        assert_eq!(
            (sum.files, sum.whole),
            if is_kept { (3, true) } else { (0, false) }
        );
    }
    assert_eq!(tree.inside(tree.root()).count(), 12);
}

#[test]
fn a_count_that_is_stopped_gives_nothing() {
    let (vfs, _) = vfs_of(Memory::of(&[("top/a", 1), ("top/sub/b", 1)]));
    let cancel = CancelToken::new();
    let mut told = Vec::new();
    let tree = grow(
        &vfs,
        &at("top"),
        &cancel,
        Duration::ZERO,
        &mut |growing: Growing| {
            told.push(growing.found);
            cancel.cancel();
        },
    );
    assert!(tree.is_none());
    let first = Found {
        files: 1,
        folders: 0,
        bytes: 1,
    };
    assert_eq!(told[0], first);
}

#[test]
fn what_is_being_counted_grows_in_the_list() {
    let files = [
        ("top/a/b/c/one.mp4", 50),
        ("top/a/b/two.png", 30),
        ("top/a/three.mp4", 7),
        ("top/b/four.zip", 5),
        ("top/five", 1),
    ];
    let (vfs, _) = vfs_of(Memory::of(&files));
    let mut told = Vec::new();
    let tree = grow(
        &vfs,
        &at("top"),
        &CancelToken::new(),
        Duration::ZERO,
        &mut |growing| told.push(growing),
    );
    assert!(tree.is_some());
    for Growing { found, items } in &told {
        // What was found is in the list, in whichever folder the count is.
        let listed = items.rows.iter().map(|row| row.sum.bytes).sum::<u64>();
        assert_eq!(listed, found.bytes);
        let mut names: Vec<_> = items.rows.iter().map(|row| &row.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), items.rows.len());
    }
    let first = told.iter().flat_map(|one| &one.items.rows);
    let of_a: Vec<_> = first.filter(|row| row.name == "a").collect();
    let begun = of_a.first().expect("it shows before it is done");
    assert!(begun.dir && !begun.sum.whole && begun.sum.bytes < 87);
    let mut before = 0;
    for row in &of_a {
        assert!(row.sum.bytes >= before);
        before = row.sum.bytes;
        assert!(!row.sum.whole || row.sum == sum(87, 3, 2), "{:?}", row.sum);
    }
    let last = of_a.last().expect("it is there");
    assert_eq!((last.sum, last.hue), (sum(87, 3, 2), Hue::Video));
}

#[test]
fn the_largest_are_the_same_in_whatever_order_they_come() {
    let picked = |numbers: &mut dyn Iterator<Item = u64>| {
        let mut largest = Largest::default();
        for number in numbers {
            // Many are as large.
            let row = || Row {
                name: format!("{number:05}").into(),
                dir: false,
                sum: sum(number / 10, 1, 0),
                hue: Hue::Other,
                share: 0.0,
                online: false,
                at: None,
            };
            largest.add(number / 10, row);
        }
        largest.finish()
    };
    let items = picked(&mut (0..3000));
    assert_eq!(items, picked(&mut (0..3000).rev()));
    assert_eq!(items.rows.len(), MOST_ROWS);
    assert_eq!(items.rest.items, 2500);
    assert_eq!(items.rows[0].name, "02990");
    assert_eq!(items.rows[499].name, "02509");
    let rows: u64 = items.rows.iter().map(|row| row.sum.bytes).sum();
    let all: u64 = (0..3000).map(|number| number / 10).sum();
    assert_eq!(rows + items.rest.bytes, all);
    let shares: f32 = items.rows.iter().map(|row| row.share).sum();
    assert!(shares < 1.0 && shares > 0.3, "{shares}");
}

// --- The window ---------------------------------------------------------------------------------

/// The window without one: what it asks for is done at once.
struct Window {
    usage: Usage,
    vfs: Vfs,
    desk: Desk,
    memory: Arc<Memory>,
    /// How many folders a tree may have.
    most: usize,
    /// What it asked a pane to show.
    shown: Vec<VPath>,
}

impl Window {
    /// The window for `way`, which was not counted yet, and what it asks for.
    fn new(memory: Memory, way: &str, drive: bool) -> (Window, Vec<UsageEffect>) {
        let (vfs, memory) = vfs_of(memory);
        let folder = at(way);
        let (usage, effects) = Usage::new(Subject { folder, drive });
        let window = Window {
            usage,
            desk: desk_of(&vfs),
            vfs,
            memory,
            most: MOST_FOLDERS,
            shown: Vec::new(),
        };
        (window, effects)
    }

    /// The window for `way`, once that is counted.
    fn of(memory: Memory, way: &str, drive: bool) -> Window {
        let (mut window, effects) = Window::new(memory, way, drive);
        window.carry_out(effects);
        window
    }

    /// The same disk with other files on it.
    fn now_has(&mut self, memory: Memory) {
        (self.vfs, self.memory) = vfs_of(memory);
    }

    fn act(&mut self, what: Do) {
        let effects = self.usage.act(what);
        self.carry_out(effects);
    }

    fn carry_out(&mut self, effects: Vec<UsageEffect>) {
        for effect in effects {
            match effect {
                UsageEffect::Work(errand) => {
                    let (number, answer) = self.run(errand, NEVER, &mut |_, _| {});
                    self.usage.answer(number, answer);
                }
                UsageEffect::Stop => {}
                UsageEffect::Show(path) => self.shown.push(path),
            }
        }
    }

    fn run(
        &self,
        errand: Errand,
        gap: Duration,
        tell: &mut dyn FnMut(u64, Answer),
    ) -> (u64, Answer) {
        let disks = (&self.vfs, &self.desk);
        let answer = errand.run_to(self.most, disks, &CancelToken::new(), gap, tell);
        answer.expect("not stopped")
    }

    fn names(&self) -> Vec<OsString> {
        let rows = self.usage.rows().iter();
        rows.map(|row| row.name.clone()).collect()
    }

    fn row(&self, name: impl AsRef<OsStr>) -> usize {
        let rows = self.usage.rows();
        let row = rows.iter().position(|row| row.name == name.as_ref());
        row.expect("a row of this name")
    }

    /// The name of the row that is chosen.
    fn chosen(&self) -> &OsStr {
        &self.usage.rows()[self.usage.cursor()].name
    }
}

/// The errand that `effects` is.
#[track_caller]
fn the_errand(effects: Vec<UsageEffect>) -> Errand {
    match <[UsageEffect; 1]>::try_from(effects) {
        Ok([UsageEffect::Work(errand)]) => errand,
        other => panic!("{other:?}"),
    }
}

fn a_disk() -> Memory {
    Memory::of(&[
        ("top/big.iso", 500),
        ("top/films/one.mkv", 900),
        ("top/films/old/two.avi", 300),
        ("top/films/old/three.avi", 200),
        ("top/work/a.rs", 50),
        ("top/work/deep/b.rs", 30),
        ("top/zero", 0),
    ])
}

#[test]
fn the_largest_come_first_with_their_share() {
    let window = Window::of(a_disk(), "top", false);
    assert_eq!(window.names(), ["films", "big.iso", "work", "zero"]);
    let rows = window.usage.rows();
    let shares: Vec<f32> = rows.iter().map(|row| row.share).collect();
    for (share, should) in shares.iter().zip([1400.0, 500.0, 80.0, 0.0]) {
        assert!((share - should / 1980.0).abs() < 1e-6, "{shares:?}");
    }
    assert_eq!(rows[0].sum, sum(1400, 3, 1));
    assert_eq!((rows[0].dir, rows[0].hue), (true, Hue::Video));
    assert_eq!((rows[1].dir, rows[1].hue), (false, Hue::Archive));
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.usage.node().map(|node| node.sum.bytes), Some(1980));
    // What is counted in the background would be in the way, and may use what was found.
    assert_eq!(
        window.desk.known(&at("top/films")),
        Some((sum(1400, 3, 1), false))
    );
    // An empty folder has no share to divide by.
    let window = Window::of(Memory::of(&[("top/a/", 0), ("top/b", 0)]), "top", false);
    assert!(window.usage.rows().iter().all(|row| row.share == 0.0));
    assert_eq!(window.usage.tiles(300.0, 200.0), []);
}

#[test]
fn entering_and_leaving_comes_back_to_the_same_row() {
    let mut window = Window::of(a_disk(), "top", false);
    assert_eq!(window.chosen(), "films");
    window.act(Do::Enter(window.row("work")));
    assert_eq!(window.usage.folder(), &at("top/work"));
    assert_eq!(window.names(), ["a.rs", "deep"]);
    assert_eq!(window.usage.cursor(), 0);
    window.act(Do::Enter(1));
    assert_eq!(window.usage.folder(), &at("top/work/deep"));
    let way: Vec<VPath> = window.usage.way().cloned().collect();
    assert_eq!(way, ["top", "top/work", "top/work/deep"].map(at));

    window.memory.listed();
    window.act(Do::Up);
    assert_eq!(window.usage.folder(), &at("top/work"));
    assert_eq!(window.chosen(), "deep");
    window.act(Do::Up);
    assert_eq!(window.chosen(), "work");
    // There is nothing above it, and nothing was read to come here.
    window.act(Do::Up);
    assert_eq!(window.usage.folder(), &at("top"));
    assert_eq!(window.memory.listed(), []);

    // The way above the picture leads back over several at once.
    window.act(Do::Enter(window.row("work")));
    window.act(Do::Enter(1));
    window.act(Do::To(2));
    assert_eq!(window.usage.folder(), &at("top/work/deep"));
    window.act(Do::To(0));
    assert_eq!(window.chosen(), "work");

    // A file is only chosen, and what is not there is not.
    window.act(Do::Enter(window.row("big.iso")));
    assert_eq!(
        (window.usage.folder(), window.chosen()),
        (&at("top"), OsStr::new("big.iso"))
    );
    window.act(Do::Enter(40));
    window.act(Do::Choose(40));
    assert_eq!(window.chosen(), "big.iso");
    window.act(Do::Move(-9));
    assert_eq!(window.usage.cursor(), 0);
    window.act(Do::Move(2));
    assert_eq!(window.chosen(), "work");
    window.act(Do::Move(i32::MAX));
    assert_eq!(window.chosen(), "zero");
}

#[test]
fn the_files_of_a_folder_are_listed_when_it_is_entered() {
    let mut window = Window::of(a_disk(), "top", false);
    window.memory.listed();
    window.act(Do::Enter(window.row("films")));
    // That one list is read, and nothing below it.
    assert_eq!(window.memory.listed(), [at("top/films")]);
    assert_eq!(window.names(), ["one.mkv", "old"]);
    assert_eq!(window.usage.rows()[1].sum, sum(500, 2, 0));
    assert_eq!(window.usage.note(), Note::default());

    // While it is read the folder before it shows, and is left by nothing but that.
    window.act(Do::Up);
    let effects = window.usage.act(Do::Enter(0));
    let errand = the_errand(effects);
    let stage = Stage::Entering {
        name: "films".into(),
        found: None,
    };
    assert_eq!(window.usage.stage(), &stage);
    assert_eq!(window.usage.folder(), &at("top"));
    assert!(matches!(window.usage.act(Do::Up)[..], [UsageEffect::Stop]));
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.usage.folder(), &at("top"));
    // What comes too late is not looked at.
    let (number, answer) = window.run(errand, NEVER, &mut |_, _| {});
    window.usage.answer(number, answer);
    assert_eq!(window.usage.folder(), &at("top"));
}

#[test]
fn a_folder_beyond_the_most_is_counted_when_entered() {
    let files = [
        ("top/a/b/c/one.png", 5),
        ("top/a/b/two.rs", 3),
        ("top/a/three", 1),
        ("top/d/e/f", 1),
    ];
    let (mut window, effects) = Window::new(Memory::of(&files), "top", false);
    window.most = 3;
    window.carry_out(effects);
    window.memory.listed();
    assert_eq!(window.usage.rows()[0].sum, sum(9, 3, 2));
    let errand = the_errand(window.usage.act(Do::Enter(0)));
    let mut told = Vec::new();
    let answer = window.run(errand, Duration::ZERO, &mut |number, answer| {
        told.push((number, answer));
    });
    assert!(told.len() > 2);
    for (number, answer) in told {
        window.usage.answer(number, answer);
        // What was found so far is said, but the folder it is in shows.
        assert_eq!(window.usage.folder(), &at("top"));
    }
    assert!(matches!(
        window.usage.stage(),
        Stage::Entering {
            found: Some(Found {
                files: 3,
                folders: 2,
                bytes: 9
            }),
            ..
        }
    ));
    assert_eq!(window.usage.progress(), None);
    window.usage.answer(answer.0, answer.1);
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.names(), ["b", "three"]);
    assert_eq!(
        window.memory.listed(),
        ["top/a", "top/a/b", "top/a/b/c", "top/a"].map(at)
    );
    // And so on further down, and back.
    window.act(Do::Enter(0));
    assert_eq!(window.names(), ["c", "two.rs"]);
    window.act(Do::Up);
    window.act(Do::Up);
    assert_eq!(window.chosen(), "a");
}

#[test]
fn a_drive_says_how_much_was_found() {
    let with = |mut memory: Memory, used: u64| {
        memory.space = Some(DiskSpace {
            total: 5000,
            free: 5000 - used,
            available: 5000 - used,
        });
        memory
    };
    let drive = |used: u64| with(a_disk(), used);
    let (mut window, effects) = Window::new(drive(2000), "top", true);
    assert_eq!(window.usage.progress(), None);
    let mut told = Vec::new();
    let errand = the_errand(effects);
    let (number, done) = window.run(errand, Duration::ZERO, &mut |number, answer| {
        told.push((number, answer));
    });
    let mut before = 0.0;
    for (number, answer) in told {
        window.usage.answer(number, answer);
        let progress = window.usage.progress().expect("it is known what is used");
        assert!((before..=1.0).contains(&progress), "{progress}");
        before = progress;
        // It is not said before all is counted.
        assert_eq!(window.usage.note().of_drive, None);
    }
    assert!(before > 0.9, "{before}");
    window.usage.answer(number, done);
    assert_eq!(window.usage.progress(), None);
    assert_eq!(window.usage.note().of_drive, Some((1980, 2000)));
    speaking(Lang::Ko, || {
        let note = words::usage_note(&window.usage);
        assert_eq!(note, "사용 중 2 KB 가운데 1.9 KB를 찾았습니다");
    });
    // It is the size that is said above it, but where that would read as all there is.
    for (used, found) in [(3000, "Found 2 KB of"), (2010, "Found 1.9 KB of")] {
        let memory = with(Memory::of(&[("top/a", 2000)]), used);
        let window = Window::of(memory, "top", true);
        speaking(Lang::En, || {
            let sum = words::usage_sum(&window.usage);
            let note = words::usage_note(&window.usage);
            assert!(sum.starts_with("2 KB"), "{sum}");
            assert!(note.starts_with(found), "{note}");
        });
    }
    // Of a folder in it that says nothing.
    window.act(Do::Enter(0));
    assert_eq!(window.usage.note().of_drive, None);
    window.act(Do::Up);
    assert!(window.usage.note().of_drive.is_some());

    // Files with several names may be more than what is used.
    let window = Window::of(drive(1000), "top", true);
    speaking(Lang::En, || {
        let note = words::usage_note(&window.usage);
        assert!(note.contains("more than the 1,000 bytes"), "{note}");
    });
    // A folder is no drive, and a drive may not say.
    assert_eq!(
        Window::of(drive(2000), "top", false).usage.note().of_drive,
        None
    );
    assert_eq!(
        Window::of(a_disk(), "top", true).usage.note().of_drive,
        None
    );
}

#[test]
fn more_than_is_used_never_reads_as_less() {
    const GB: u64 = 1 << 30;
    let note = |found: u64, used: u64| {
        let mut memory = Memory::of(&[("top/a", found)]);
        memory.space = Some(DiskSpace {
            total: 2 * used,
            free: used,
            available: used,
        });
        let window = Window::of(memory, "top", true);
        assert_eq!(window.usage.note().of_drive, Some((found, used)));
        words::usage_note(&window.usage)
    };
    speaking(Lang::En, || {
        let said = note(4129 * GB / 10, 4126 * GB / 10);
        assert!(
            said.starts_with("Found 413 GB, more than the 412 GB in use"),
            "{said}"
        );
        let said = note(4129 * GB / 10, 4123 * GB / 10);
        assert!(said.contains("413 GB, more than the 412 GB"), "{said}");
        let said = note(198 * GB / 100, 196 * GB / 100);
        assert!(said.contains("2 GB, more than the 1.9 GB"), "{said}");
        // Nor does less read as more, or as all.
        let said = note(4126 * GB / 10, 4129 * GB / 10);
        assert_eq!(said, "Found 412 GB of the 413 GB in use");
    });
}

#[test]
fn what_was_left_out_is_said() {
    let mut memory = Memory::of(&[
        ("top/locked/a", 5),
        ("top/also/locked/a", 5),
        ("top/cloud/b", 7),
        ("top/disk/c", 1),
        ("top/d.pdf", 40),
        ("top/away.pdf", 30),
    ]);
    memory.item("top/cloud").attributes |= Attributes::OFFLINE;
    memory.item("top/away.pdf").attributes |= Attributes::OFFLINE;
    memory.item("top/disk").volume_id = Some(VolumeId(2));
    let mut window = Window::of(memory, "top", false);
    let note = Note {
        unreadable: 2,
        online: 1,
        elsewhere: 1,
        ..Note::default()
    };
    assert_eq!(window.usage.note(), note);
    speaking(Lang::Ko, || {
        assert_eq!(
            words::usage_note(&window.usage),
            "읽지 못한 폴더 2개 · 아직 내려받지 않아 뺀 폴더 1개 · 다른 드라이브라서 뺀 폴더 1개"
        );
    });
    // The other disk is not among the rows, and a file counts with all it is large wherever it is.
    assert_eq!(
        window.names(),
        ["d.pdf", "away.pdf", "also", "cloud", "locked"]
    );
    let rows = window.usage.rows();
    let online: Vec<bool> = rows.iter().map(|row| row.online).collect();
    assert_eq!(online, [false, true, false, true, false]);
    assert_eq!(rows[1].sum.bytes, 30);

    // What cannot be read says why, and what is online only is not listed.
    window.act(Do::Enter(window.row("locked")));
    let why = Unlisted::Failed(ErrorKind::PermissionDenied);
    assert_eq!(window.usage.note().unlisted, Some(why));
    assert!(!window.usage.note().changed);
    speaking(Lang::En, || {
        let said = words::usage_message(&window.usage).expect("there is no picture");
        assert!(said.starts_with("This folder couldn't be read: "), "{said}");
    });
    window.act(Do::Up);
    window.memory.listed();
    window.act(Do::Enter(window.row("cloud")));
    assert_eq!(window.usage.note().unlisted, Some(Unlisted::Online));
    assert_eq!(window.memory.listed(), []);
    assert!(words::usage_message(&window.usage).is_some());
}

#[test]
fn a_job_below_says_that_it_changed() {
    let mut window = Window::of(a_disk(), "top", false);
    window
        .usage
        .touched(&[at("other"), at("topmost"), VPath::archive(&at("x.zip"))]);
    assert!(!window.usage.note().changed);
    window.usage.touched(&[at("other"), at("top/films/old")]);
    assert!(window.usage.note().changed);
    speaking(Lang::Ko, || {
        assert_eq!(words::usage_note(&window.usage), "내용이 바뀌었습니다");
    });
    // All of it is as it was counted, wherever the user is.
    window.act(Do::Enter(window.row("work")));
    assert!(window.usage.note().changed);
    window.act(Do::CountAgain);
    assert!(!window.usage.note().changed);

    // What changes while it is counted may be counted or not.
    window.usage.touched(&[at("top")]);
    let errand = the_errand(window.usage.act(Do::CountAgain));
    window.usage.touched(&[at("top")]);
    let (number, answer) = window.run(errand, NEVER, &mut |_, _| {});
    window.usage.answer(number, answer);
    assert!(window.usage.note().changed);
    // To an archive in it something was added.
    window.act(Do::CountAgain);
    let archive = VPath::archive(&at("top/a.zip"))
        .join("sub")
        .expect("a name");
    window.usage.touched(&[archive]);
    assert!(window.usage.note().changed);
}

#[test]
fn what_is_another_than_it_was_counted_says_so() {
    let mut window = Window::of(a_disk(), "top", false);
    // A folder is gone, one is new, and a file has grown.
    window.now_has(Memory::of(&[
        ("top/films/one.mkv", 905),
        ("top/films/new/four.avi", 7),
        ("top/work/a.rs", 950),
        ("top/work/deep/b.rs", 30),
    ]));
    window.act(Do::Enter(window.row("films")));
    assert_eq!(window.names(), ["one.mkv", "new"]);
    assert!(window.usage.note().changed);
    // That one was never counted: nobody knows what it holds before it is entered.
    speaking(Lang::En, || {
        assert_eq!(words::usage_size(&window.usage.rows()[1].sum), "Unknown");
    });
    window.act(Do::Enter(1));
    assert_eq!(window.names(), ["four.avi"]);
    assert!(!window.usage.note().changed);
    window.act(Do::To(0));
    assert!(!window.usage.note().changed);
    window.act(Do::Enter(window.row("work")));
    assert!(window.usage.note().changed);
    // One that is gone altogether, with what was known to be in it.
    window.act(Do::Up);
    window.now_has(Memory::of(&[("top/other", 1)]));
    window.act(Do::Enter(window.row("films")));
    let gone = Unlisted::Failed(ErrorKind::NotFound);
    assert_eq!(window.usage.note().unlisted, Some(gone));
    assert_eq!(window.names(), ["old"]);
    // There is a picture of that, and the reason is said below it.
    assert_eq!(words::usage_message(&window.usage), None);
    speaking(Lang::En, || {
        let note = words::usage_note(&window.usage);
        assert!(note.starts_with("This folder couldn't be read"), "{note}");
    });

    // What always changes a little is not worth a word.
    let mut window = Window::of(Memory::of(&[("top/a/log", 10_000)]), "top", false);
    window.now_has(Memory::of(&[("top/a/log", 10_090)]));
    window.act(Do::Enter(0));
    assert!(!window.usage.note().changed);
}

#[test]
fn a_folder_that_is_new_says_so() {
    // Nothing else is another than it was, and no job of this app made it.
    let mut window = Window::of(Memory::of(&[("top/dl/a", 100)]), "top", false);
    let now = || Memory::of(&[("top/dl/a", 100), ("top/dl/new/big", 50_000)]);
    window.now_has(now());
    window.act(Do::Enter(0));
    assert_eq!(window.names(), ["a", "new"]);
    assert!(window.usage.note().changed);
    // What it holds is not in the sum.
    speaking(Lang::En, || {
        let size = window.usage.node().map(|node| words::usage_size(&node.sum));
        assert_eq!(size.as_deref(), Some("100 bytes+"));
    });
    window.act(Do::CountAgain);
    assert_eq!(window.names(), ["new", "a"]);
    assert!(!window.usage.note().changed);
    assert!(window.usage.node().expect("a folder").sum.whole);

    // It may be none of those that are listed.
    let files: Vec<(String, u64)> = (1..=600)
        .map(|size| (format!("top/dl/{size:03}"), size))
        .collect();
    let mut files: Vec<(&str, u64)> = files.iter().map(|(way, size)| (&**way, *size)).collect();
    let mut window = Window::of(Memory::of(&files), "top", false);
    files.push(("top/dl/new/big", 50_000));
    window.now_has(Memory::of(&files));
    window.act(Do::Enter(0));
    assert!(!window.names().contains(&"new".into()));
    assert!(window.usage.note().changed);

    // Another disk that is mounted there now is not of this one, but is there.
    let mut window = Window::of(Memory::of(&[("top/media/", 0), ("top/a", 1)]), "top", false);
    let mut memory = Memory::of(&[("top/media/usb/b", 7), ("top/a", 1)]);
    memory.item("top/media/usb").volume_id = Some(VolumeId(2));
    window.now_has(memory);
    window.act(Do::Enter(window.row("media")));
    assert!(window.usage.note().changed);
}

#[test]
fn what_no_count_enters_is_not_new() {
    // The top is there once more, and another disk.
    let memory = |new: &[(&str, u64)]| {
        let old = [
            ("top/sub/a", 5),
            ("top/sub/back/", 0),
            ("top/sub/disk/b", 7),
            ("top/sub/deep/disk/c", 7),
            ("top/sub/odd/", 0),
        ];
        let mut memory = Memory::of(&[&old, new].concat());
        memory.item("top/sub/back").file_id = memory.item("top").file_id;
        memory.item("top/sub/disk").volume_id = Some(VolumeId(2));
        memory.item("top/sub/deep/disk").volume_id = Some(VolumeId(2));
        // No path can have such a name, as one with a colon that another system made on a disk of Windows.
        memory.item("top/sub/odd").name = "o/dd".into();
        memory
    };
    let mut window = Window::of(memory(&[]), "top", false);
    for _ in 0..2 {
        window.act(Do::Enter(0));
        assert_eq!(window.usage.folder(), &at("top/sub"));
        assert_eq!(window.names(), ["a", "back", "deep", "o/dd"]);
        assert!(!window.usage.note().changed);
        window.act(Do::CountAgain);
        assert!(!window.usage.note().changed);
        window.act(Do::Up);
    }
    // Beside them one that is new is seen all the same, whatever kind it is.
    window.now_has(memory(&[("top/sub/new/d", 1)]));
    window.act(Do::Enter(0));
    assert!(window.usage.note().changed);
    window.act(Do::Up);
    let mut other = memory(&[("top/sub/usb/d", 1)]);
    other.item("top/sub/usb").volume_id = Some(VolumeId(3));
    window.now_has(other);
    window.act(Do::Enter(0));
    assert!(window.usage.note().changed);
}

#[test]
fn what_is_not_known_is_not_said_to_be_empty() {
    #[track_caller]
    fn says(window: &Window, should: &str) {
        speaking(Lang::En, || {
            let said = words::usage_message(&window.usage);
            assert_eq!(said.as_deref(), Some(should));
        });
    }
    let of = |change: &dyn Fn(&mut Memory)| {
        let mut memory = Memory::of(&[("top/one/a", 5)]);
        change(&mut memory);
        Window::of(memory, "top", false)
    };
    let unknown = "It isn't known how much this folder holds";
    // It holds the disks that are mounted in it, and nothing else.
    let window = of(&|memory| memory.item("top/one").volume_id = Some(VolumeId(2)));
    assert_eq!(window.names(), Vec::<OsString>::new());
    assert_eq!(window.usage.note().elsewhere, 1);
    says(&window, unknown);
    // One that is online only, one that cannot be read, and one that is counted elsewhere.
    let window = of(&|memory| memory.item("top/one").attributes |= Attributes::OFFLINE);
    assert_eq!(window.names(), ["one"]);
    says(&window, unknown);
    says(
        &Window::of(Memory::of(&[("top/locked/a", 5)]), "top", false),
        unknown,
    );
    let window = of(&|memory| memory.item("top/one").file_id = memory.item("top").file_id);
    assert_eq!(window.names(), ["one"]);
    says(&window, unknown);
    // A disk that is mounted since it was counted.
    let mut window = Window::of(Memory::of(&[("top/media/", 0)]), "top", false);
    let mut memory = Memory::of(&[("top/media/usb/b", 7)]);
    memory.item("top/media/usb").volume_id = Some(VolumeId(2));
    window.now_has(memory);
    window.act(Do::Enter(0));
    says(&window, unknown);

    // What is known to be nothing is said to be.
    let window = Window::of(Memory::of(&[("top/", 0)]), "top", false);
    says(&window, "This folder is empty");
    let window = Window::of(Memory::of(&[("top/a", 0), ("top/b/", 0)]), "top", false);
    says(&window, "No file here takes any room");
    // So is one that was emptied since.
    let mut window = Window::of(Memory::of(&[("top/a/b", 5)]), "top", false);
    window.now_has(Memory::of(&[("top/a/", 0)]));
    window.act(Do::Enter(0));
    says(&window, "This folder is empty");
}

#[test]
fn counting_again_comes_back_to_the_same_folder() {
    let mut window = Window::of(a_disk(), "top", false);
    window.act(Do::Enter(window.row("films")));
    window.act(Do::Enter(window.row("old")));
    window.act(Do::Choose(1));
    assert_eq!(window.chosen(), "three.avi");
    window.now_has(Memory::of(&[
        ("top/films/one.mkv", 900),
        ("top/films/old/two.avi", 300),
        ("top/films/old/three.avi", 800),
        ("top/work/a.rs", 5000),
    ]));
    // What was counted before shows until all is counted, and no folder is entered meanwhile.
    let errand = the_errand(window.usage.act(Do::CountAgain));
    assert_eq!(window.usage.stage(), &Stage::Counting(Found::default()));
    // It is being counted: nothing begins anew.
    assert!(window.usage.act(Do::CountAgain).is_empty());
    let mut told = Vec::new();
    let (number, done) = window.run(errand, Duration::ZERO, &mut |number, answer| {
        told.push((number, answer));
    });
    for (number, answer) in told {
        window.usage.answer(number, answer);
        assert_eq!(window.names(), ["two.avi", "three.avi"]);
    }
    assert!(matches!(
        window.usage.stage(),
        Stage::Counting(Found { files: 4, .. })
    ));
    window.usage.answer(number, done);
    assert_eq!(window.usage.folder(), &at("top/films/old"));
    assert_eq!(window.names(), ["three.avi", "two.avi"]);
    assert_eq!(window.chosen(), "three.avi");
    window.act(Do::To(0));
    assert_eq!(window.names(), ["work", "films"]);
    assert_eq!(window.chosen(), "films");

    // As far as the folders are still there; and who went back meanwhile stays there.
    window.act(Do::Enter(1));
    window.act(Do::Enter(window.row("old")));
    window.now_has(Memory::of(&[("top/films/one.mkv", 900)]));
    window.act(Do::CountAgain);
    assert_eq!(window.usage.folder(), &at("top/films"));
    let errand = the_errand(window.usage.act(Do::CountAgain));
    assert!(window.usage.act(Do::Up).is_empty());
    assert!(window.usage.act(Do::Enter(0)).is_empty(), "it has to wait");
    let (number, done) = window.run(errand, NEVER, &mut |_, _| {});
    window.usage.answer(number, done);
    assert_eq!(window.usage.folder(), &at("top"));
}

#[test]
fn what_was_found_shows_while_it_is_counted() {
    let (mut window, effects) = Window::new(a_disk(), "top", false);
    assert!(window.usage.is_busy());
    assert_eq!(window.names(), Vec::<OsString>::new());
    assert!(words::usage_message(&window.usage).is_some());
    // Nothing is there to be done with yet.
    for what in [Do::Move(1), Do::Enter(0), Do::Up, Do::To(3)] {
        assert!(window.usage.act(what).is_empty());
    }
    let mut told = Vec::new();
    window.run(
        the_errand(effects),
        Duration::ZERO,
        &mut |number, answer| {
            told.push((number, answer));
        },
    );
    let mut most = 0;
    let told_last = told.len() - 2;
    for (number, answer) in told.into_iter().take(told_last) {
        window.usage.answer(number, answer);
        most = most.max(window.usage.rows().len());
        // The largest is chosen until the user chooses.
        assert_eq!(window.usage.cursor(), 0);
    }
    assert!(most >= 2, "{most}");
    window.usage.act(Do::Choose(1));
    let found = window.names();

    // Stopped, it keeps them, and a folder in it can be counted by itself.
    assert!(matches!(
        window.usage.act(Do::Stop)[..],
        [UsageEffect::Stop]
    ));
    assert_eq!(window.usage.stage(), &Stage::Stopped);
    assert!(window.usage.act(Do::Stop).is_empty());
    assert_eq!(window.names(), found);
    assert!(!window.usage.node().expect("a folder").sum.whole);
    let folder = window.usage.rows().iter().position(|row| row.dir);
    window.act(Do::Enter(folder.expect("one was done")));
    assert_eq!(window.usage.stage(), &Stage::Still);
    window.act(Do::Up);
    assert_eq!(window.usage.stage(), &Stage::Stopped);
    window.act(Do::CountAgain);
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.names(), ["films", "big.iso", "work", "zero"]);

    // What was counted to the end stays when it is stopped the second time.
    window.usage.act(Do::CountAgain);
    window.usage.act(Do::Stop);
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.names().len(), 4);
}

#[test]
fn a_worker_that_breaks_off_is_not_waited_for() {
    let (mut window, effects) = Window::new(a_disk(), "top", false);
    let errand = the_errand(effects);
    window.usage.failed(errand.number + 1);
    assert!(window.usage.is_busy());
    window.usage.failed(errand.number);
    assert_eq!(window.usage.stage(), &Stage::Failed);
    window.act(Do::CountAgain);
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.names().len(), 4);
}

#[test]
fn another_drive_is_counted_in_its_place() {
    let memory = Memory::of(&[("one/a", 5), ("two/b", 7), ("two/c/d", 1)]);
    let (mut window, effects) = Window::new(memory, "one", true);
    let old = the_errand(effects);
    window.usage.touched(&[at("one")]);
    let subject = Subject {
        folder: at("two"),
        drive: false,
    };
    let effects = window.usage.turn_to(subject.clone());
    assert_eq!(window.usage.subject(), &subject);
    let (number, answer) = window.run(old, NEVER, &mut |_, _| {});
    window.usage.answer(number, answer);
    assert_eq!(window.names(), Vec::<OsString>::new());
    window.carry_out(effects);
    assert_eq!(window.names(), ["b", "c"]);
    assert_eq!(window.usage.note(), Note::default());
}

#[test]
fn a_pane_shows_what_is_chosen() {
    let mut window = Window::of(a_disk(), "top", false);
    window.act(Do::Choose(1));
    window.act(Do::ShowInPane);
    window.act(Do::Enter(window.row("work")));
    window.act(Do::ShowInPane);
    assert_eq!(window.shown, [at("top/big.iso"), at("top/work/a.rs")]);
    // The folder itself, when there is nothing in it.
    let mut window = Window::of(Memory::of(&[("top/a/", 0)]), "top/a", false);
    window.act(Do::ShowInPane);
    assert_eq!(window.shown, [at("top/a")]);
    speaking(Lang::En, || {
        let said = words::usage_message(&window.usage);
        assert_eq!(said.as_deref(), Some("This folder is empty"));
    });
}

#[test]
fn the_rest_is_what_has_no_tile() {
    let files: Vec<(String, u64)> = (0..700)
        .map(|number| (format!("top/{number:03}"), number / 2))
        .collect();
    let files: Vec<(&str, u64)> = files.iter().map(|(way, size)| (&**way, *size)).collect();
    let window = Window::of(Memory::of(&files), "top", false);
    assert_eq!(window.usage.rows().len(), MOST_ROWS);
    assert_eq!(window.usage.rest_of_rows().items, 200);
    let tiles = window.usage.tiles(800.0, 600.0);
    assert_eq!(tiles.len(), MOST_TILES + 1);
    assert_eq!(tiles.last().map(|tile| tile.item), Some(None));
    let rest = window.usage.rest_of(&tiles);
    let shown: u64 = (640..700).map(|number| number / 2).sum();
    let all: u64 = (0..700).map(|number| number / 2).sum();
    assert_eq!(
        rest,
        Rest {
            items: 640,
            bytes: all - shown
        }
    );
    speaking(Lang::Ko, || {
        assert_eq!(words::usage_rest(rest.items), "그 밖 640개");
    });
}

/// A folder of 100,000 files and folders: the worker picks the largest, and the window lays their tiles. It
/// measures, and decides nothing: see `stickers/tests/measure.rs`.
#[test]
#[ignore = "measures, and decides nothing"]
fn measure_the_tiles_of_very_many() {
    let files: Vec<(String, u64)> = (0..100_000_u64)
        .map(|number| {
            let way = match number % 10 {
                0 => format!("top/folder {number}/a.bin"),
                _ => format!("top/file {number}.bin"),
            };
            (way, number * 7_919 % 100_003 * 1_000)
        })
        .collect();
    let files: Vec<(&str, u64)> = files.iter().map(|(way, size)| (&**way, *size)).collect();
    let (vfs, _) = vfs_of(Memory::of(&files));
    let tree = Arc::new(tree_of(&vfs, "top"));
    let mut picked = Times::default();
    for _ in 0..9 {
        let never = CancelToken::new();
        let level = picked.of(|| look(&vfs, &tree, tree.root(), at("top"), true, &never));
        let rows = level.expect("not stopped").items.rows.len();
        assert!(rows > 0, "nothing was picked");
    }
    let window = Window::of(Memory::of(&files), "top", false);
    let mut laid = Times::default();
    for width in 0..1_000_u16 {
        laid.of(|| window.usage.tiles(600.0 + f32::from(width), 700.0));
    }
    picked.tell("worker: the largest are picked");
    laid.tell("window: the tiles are laid once more");
}

#[test]
fn a_folder_that_is_gone_says_so() {
    let mut window = Window::of(a_disk(), "nowhere", true);
    let gone = Unlisted::Failed(ErrorKind::NotFound);
    assert_eq!(window.usage.note().unlisted, Some(gone));
    assert_eq!(window.usage.stage(), &Stage::Still);
    assert_eq!(window.names(), Vec::<OsString>::new());
    window.act(Do::ShowInPane);
    assert_eq!(window.shown, [at("nowhere")]);
    // So is one that turned out to be a file.
    let window = Window::of(a_disk(), "top/big.iso", false);
    let file = Unlisted::Failed(ErrorKind::NotADirectory);
    assert_eq!(window.usage.note().unlisted, Some(file));
}

#[test]
fn a_list_that_breaks_off_leaves_the_folders() {
    // It is counted while it can be read, and cannot be when it is entered.
    let (vfs, _) = vfs_of(Memory::of(&[("top/now/sub/a", 5), ("top/now/b", 7)]));
    let tree = Arc::new(tree_of(&vfs, "top/now"));
    let (locked, _) = vfs_of(Memory::of(&[("top/locked/sub/a", 5), ("top/locked/b", 7)]));
    let level = look(
        &locked,
        &tree,
        tree.root(),
        at("top/locked"),
        true,
        &CancelToken::new(),
    );
    let level = level.expect("not stopped");
    assert_eq!(level.items.rows.len(), 1);
    assert_eq!(level.items.rows[0].name, "sub");
    assert!(!level.differs);
}

/// As a volume without a letter on Windows: what it leads to can be read by way of the link alone.
#[test]
fn a_link_to_what_has_no_other_name_is_counted() {
    let mut memory = Memory::of(&[("top/mnt/a", 5), ("top/mnt/sub/b.mkv", 70)]);
    memory.item("top/mnt").kind = EntryKind::Symlink;
    let mut window = Window::of(memory, "top/mnt", true);
    assert_eq!(
        window.usage.node().map(|node| node.sum),
        Some(sum(75, 2, 1))
    );
    assert_eq!(window.usage.note(), Note::default());
    assert_eq!(window.names(), ["sub", "a"]);
    assert_eq!(window.usage.tiles(300.0, 200.0).len(), 2);
    window.act(Do::Enter(0));
    assert_eq!(window.usage.folder(), &at("top/mnt/sub"));
    assert_eq!(window.names(), ["b.mkv"]);
    window.act(Do::CountAgain);
    assert_eq!(window.usage.folder(), &at("top/mnt/sub"));
    assert_eq!(window.usage.note(), Note::default());
}

/// What the worker tells on the way of where the folder is.
fn told_at(vfs: &Vfs, desk: &Desk, errand: Errand) -> (Vec<VPath>, Answer) {
    let mut places = Vec::new();
    let mut tell = |_, answer| {
        if let Answer::At(place) = answer {
            places.push(place);
        }
    };
    let done = errand.run(vfs, desk, &CancelToken::new(), NEVER, &mut tell);
    (places, done.expect("not stopped").1)
}

/// The disk is known by where the links lead, and the folder stays what it was asked for as.
#[test]
fn where_the_folder_is_is_known_once_it_is_counted() {
    let mut memory = Memory::of(&[("top/link/a", 5), ("top/link/sub/b", 70), ("top/else/c", 1)]);
    memory.leads = Some((at("top/link"), at("stick/photos")));
    let (vfs, _) = vfs_of(memory);
    let desk = desk_of(&vfs);
    let names = |usage: &Usage| usage.names().cloned().collect::<Vec<_>>();
    let subject = |way: &str| Subject {
        folder: at(way),
        drive: false,
    };
    let (mut usage, effects) = Usage::new(subject("top/link"));
    assert_eq!(names(&usage), [at("top/link")]);
    let errand = the_errand(effects);
    let number = errand.number;
    assert_eq!(errand.names(), [at("top/link")]);
    let (places, done) = told_at(&vfs, &desk, errand);
    assert_eq!(places, [at("stick/photos")]);
    for place in places {
        usage.answer(number, Answer::At(place));
    }
    assert!(usage.is_busy(), "it goes on");
    let both = [at("top/link"), at("stick/photos")];
    assert_eq!(names(&usage), both);
    usage.answer(number, done);
    assert_eq!(names(&usage), both);
    assert_eq!(usage.folder(), &at("top/link"));
    // A folder in it is on the same disk, by both names.
    let errand = the_errand(usage.act(Do::Enter(0)));
    assert_eq!(
        errand.names(),
        [at("top/link/sub"), at("stick/photos")],
        "the second tells the disk"
    );
    usage.act(Do::Up);
    // A link may lead elsewhere by the next time, and another folder is no link.
    usage.act(Do::CountAgain);
    assert_eq!(names(&usage), [at("top/link")]);
    usage.answer(number, Answer::At(at("stick/old")));
    assert_eq!(names(&usage), [at("top/link")], "nobody waits for that one");
    let errand = the_errand(usage.turn_to(subject("top/else")));
    assert_eq!(names(&usage), [at("top/else")]);
    assert_eq!(told_at(&vfs, &desk, errand).0, []);
}

/// What the window counted is known to the lists too, of the disk it was counted on alone.
#[test]
fn what_was_counted_is_known_of_the_disk_it_is_on() {
    let (vfs, memory) = vfs_of(a_disk());
    let desk = desk_of(&vfs);
    memory.put_in(&at("top"), "red");
    let (_, effects) = Usage::new(Subject {
        folder: at("top"),
        drive: false,
    });
    told_at(&vfs, &desk, the_errand(effects));
    desk.listed(&at("top"));
    assert!(desk.known(&at("top/films")).is_some());
    memory.put_in(&at("top"), "blue");
    desk.listed(&at("top"));
    assert_eq!(desk.known(&at("top/films")), None);
}

/// The link may be further up in the path: the folder in the one it leads to is there all the same.
#[cfg(unix)]
#[test]
fn a_folder_below_a_link_is_known_by_where_it_is() {
    let dir = tempfile::tempdir().expect("a folder");
    let top = dir.path().canonicalize().expect("the folder");
    std::fs::create_dir_all(top.join("stick/photos")).expect("the folders");
    std::os::unix::fs::symlink("stick", top.join("link")).expect("a link");
    let vfs = Vfs::with_local();
    let desk = Desk::new(vfs.clone());
    let path = |way: &str| VPath::local(top.join(way)).expect("a path");
    let places = |way: &str| {
        let folder = path(way);
        let (_, effects) = Usage::new(Subject {
            folder,
            drive: false,
        });
        told_at(&vfs, &desk, the_errand(effects)).0
    };
    assert_eq!(places("link/photos"), [path("stick/photos")]);
    assert_eq!(places("link"), [path("stick")]);
    assert_eq!(places("stick/photos"), []);
}

/// A real disk is asked for what the link leads to.
#[cfg(unix)]
#[test]
fn a_link_is_counted_as_what_it_leads_to() {
    let dir = tempfile::tempdir().expect("a folder");
    let inside = dir.path().join("real").join("sub");
    std::fs::create_dir_all(&inside).expect("the folders");
    std::fs::write(inside.join("a.txt"), "12345").expect("a file");
    std::fs::write(dir.path().join("real").join("b.txt"), "1").expect("a file");
    std::os::unix::fs::symlink("real", dir.path().join("link")).expect("a link");
    let link = VPath::local(dir.path().join("link")).expect("a path");
    let vfs = Vfs::with_local();
    let desk = Desk::new(vfs.clone());
    let (mut usage, effects) = Usage::new(Subject {
        folder: link.clone(),
        drive: false,
    });
    let run = |errand: Errand| {
        let answer = errand.run(&vfs, &desk, &CancelToken::new(), NEVER, &mut |_, _| {});
        answer.expect("not stopped")
    };
    let (number, answer) = run(the_errand(effects));
    usage.answer(number, answer);
    assert_eq!(usage.node().map(|node| node.sum), Some(sum(6, 2, 1)));
    assert_eq!(usage.note(), Note::default());
    // Everything is where the user asked for it.
    let (number, answer) = run(the_errand(usage.act(Do::Enter(0))));
    usage.answer(number, answer);
    assert_eq!(usage.folder(), &link.join("sub").expect("a name"));
    assert_eq!(usage.rows()[0].name, "a.txt");
}

#[test]
fn the_words_say_each_size_and_kind() {
    let more = Sum {
        whole: false,
        ..sum(3 << 30, 1, 0)
    };
    let row = |dir, online, hue| Row {
        name: "a".into(),
        dir,
        sum: more,
        hue,
        share: 0.256,
        online,
        at: None,
    };
    speaking(Lang::Ko, || {
        assert_eq!(words::usage_size(&more), "3 GB+");
        assert_eq!(words::usage_size_spoken(&more), "3 GB 이상");
        assert_eq!(words::usage_size(&sum(3 << 30, 1, 0)), "3 GB");
        assert_eq!(words::usage_share(0.256), "25%");
        assert_eq!(words::usage_share(0.004), "1% 미만");
        assert_eq!(words::usage_share(0.0), "0%");
        let said = words::usage_row(&row(true, false, Hue::Video));
        assert_eq!(said, "a 폴더, 3 GB 이상, 25%, 가장 많은 것은 동영상");
        let said = words::usage_row(&row(false, true, Hue::Video));
        assert_eq!(said, "a, 3 GB 이상, 25%, 동영상");
    });
    for lang in Lang::ALL {
        speaking(lang, || {
            let kinds = Hue::ALL.map(words::usage_kind);
            let all: std::collections::BTreeSet<&str> = kinds.into_iter().collect();
            assert_eq!(all.len(), Hue::ALL.len());
        });
    }
}
