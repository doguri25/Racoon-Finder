//! 중복 파일 찾기… (DUP-01): which folders the window opens with, a file of it in a pane, and the job
//! it asks for.

use super::*;
use crate::dups::Asked;
use rf_jobs::{ConflictPolicy, DedupeAct, JobSpec, TransferItem};
use rf_vfs::ShellPlace;

/// What Ctrl+Shift+F9 does in `state`: [`press`] reads the keys of Windows on every system.
fn asked(state: &mut AppState) -> Vec<Effect> {
    let mods = Mods {
        shift: true,
        ..CTRL
    };
    press(state, &special(Key::F9), mods).expect("the key is used")
}

#[test]
fn it_looks_in_the_folders_chosen_or_in_the_one_that_shows() {
    let mut state = ready(vec![dir("one"), dir("two"), file("z.txt")], vec![]);
    let here = state.tab(LEFT).location().clone();
    let at = |name: &str| here.join(name).unwrap();
    assert_eq!(asked(&mut state), [Effect::FindDups(vec![here.clone()])]);
    state.click_row(LEFT, 0, false, false);
    assert_eq!(asked(&mut state), [Effect::FindDups(vec![at("one")])]);
    state.click_row(LEFT, 1, true, false);
    let both = vec![at("one"), at("two")];
    assert_eq!(asked(&mut state), [Effect::FindDups(both)]);
    // With a file besides them it is the folder they are in that is meant.
    state.click_row(LEFT, 2, true, false);
    assert_eq!(asked(&mut state), [Effect::FindDups(vec![here.clone()])]);
    // The menu of the part without rows means that one whatever is chosen.
    state.click_row(LEFT, 0, false, false);
    assert_eq!(state.folder_dups(), [Effect::FindDups(vec![here])]);
}

#[test]
fn it_looks_only_in_folders_of_a_disk() {
    let mut state = ready(vec![], vec![]);
    state.go_to(ShellPlace::Trash.path());
    let notice = [Effect::Notice(words::dups_only_disks().to_owned())];
    assert_eq!(asked(&mut state), notice);
    assert_eq!(state.folder_dups(), notice);
    let shown = state.folders_at_hand();
    assert!(shown.iter().all(|folder| folder.as_local().is_some()));
}

#[test]
fn the_folders_that_show_are_offered_first() {
    let mut state = ready(vec![], vec![]);
    let folders = [LEFT, RIGHT].map(|side| state.tab(side).location().clone());
    assert_eq!(state.folders_at_hand()[..2], folders);
    press(&mut state, &special(Key::Tab), NONE);
    let [left, right] = folders;
    assert_eq!(state.folders_at_hand()[..2], [right, left]);
}

#[test]
fn a_file_shows_in_the_active_pane() {
    let mut state = ready(vec![], vec![]);
    press(&mut state, &special(Key::Tab), NONE);
    let left = state.tab(LEFT).location().clone();
    let there = folder("there");
    let effects = state.show_dup(&there.join("a.txt").unwrap());
    assert_eq!(the_load(&effects).path, there);
    assert_eq!(state.tab(LEFT).location(), &left);
}

#[test]
fn files_of_one_name_gather_in_one_folder_under_numbers() {
    let mut state = ready(vec![], vec![]);
    let (one, two) = (folder("one"), folder("two"));
    let items = vec![TransferItem {
        source: one.join("a.txt").unwrap(),
        target: two.join("a.txt").unwrap(),
    }];
    let effects = state.thin_dups(Asked::Move(items.clone()));
    let [Effect::Job(JobEffect::Submit { spec, .. })] = &effects[..] else {
        panic!("{effects:?}");
    };
    let JobSpec::Transfer(spec) = spec else {
        panic!("{spec:?}");
    };
    assert_eq!(spec.items, items);
    assert_eq!(spec.options.conflict, ConflictPolicy::AutoRename);
    let thin = Asked::Thin {
        act: DedupeAct::Link,
        alike: Vec::new(),
    };
    let effects = state.thin_dups(thin);
    let [Effect::Job(JobEffect::Submit { spec, .. })] = &effects[..] else {
        panic!("{effects:?}");
    };
    assert!(matches!(spec, JobSpec::Dedupe(spec) if spec.act == DedupeAct::Link && !spec.resumed));
}

#[test]
fn no_job_begins_while_the_app_quits() {
    let mut state = ready(vec![], vec![]);
    state.quitting = true;
    let effects = state.thin_dups(Asked::Move(vec![TransferItem {
        source: folder("one").join("a.txt").unwrap(),
        target: folder("two").join("a.txt").unwrap(),
    }]));
    assert_eq!(effects, []);
}
