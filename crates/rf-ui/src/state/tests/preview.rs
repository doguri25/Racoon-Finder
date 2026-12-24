//! The preview panel (VIEW-02) and quick look (VIEW-01): what they follow, the requests for a
//! worker and their generations, the keys of quick look, and Space while a name is typed.

use std::time::Duration;

use super::*;
use crate::keys::QuickLookKey;
use crate::preview::{
    Ask, DocumentAsk, DocumentNews, DocumentPreview, Drawer, FolderSize, ItemCount, PreviewContent,
    PreviewImage, Previewed, Withheld,
};
use crate::words;
use rf_platform::document::{Handler, Turn};
use rf_vfs::Change;

/// The one request for a preview among `effects`.
fn the_preview(effects: &[Effect]) -> PreviewRequest {
    let requests: Vec<&PreviewRequest> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Preview(request) => Some(request),
            _ => None,
        })
        .collect();
    match requests.as_slice() {
        [request] => (*request).clone(),
        other => panic!("one preview, not {other:?} in {effects:?}"),
    }
}

/// The name of the item the preview shows.
fn previewed_name(state: &AppState) -> Option<&str> {
    state
        .preview()
        .map(|shown| shown.entry.name.to_str().expect("test names are text"))
}

/// The rows of the left pane: folders and files mixed, as a sort without folders first gives.
fn mixed() -> Vec<Entry> {
    vec![
        dir("d1"),
        file("a.txt"),
        dir("d2"),
        file("b.png"),
        file("c.md"),
    ]
}

/// A folder with `items` items, of so many bytes.
fn holding(items: usize, bytes: Option<u64>) -> PreviewContent {
    let count = ItemCount { items, more: false };
    let size = bytes.map(|bytes| FolderSize { bytes, whole: true });
    PreviewContent::Folder { count, size }
}

/// The preview panel shown, and what it asks for first.
fn with_panel(left: Vec<Entry>, right: Vec<Entry>) -> (AppState, Vec<Effect>) {
    let mut state = ready(left, right);
    assert_eq!(state.follow_preview(), [], "nothing while nothing shows");
    press(&mut state, "p", ALT).expect("the preview panel's key");
    let effects = state.follow_preview();
    (state, effects)
}

#[test]
fn the_panel_follows_the_active_pane_s_cursor_the_list_s_own_too() {
    let (mut state, effects) = with_panel(mixed(), vec![file("x.jpg")]);
    // The cursor the list placed is on the first row: a folder, whose items a worker counts.
    let first = the_preview(&effects);
    assert_eq!(first.path, folder("a").join("d1").expect("a name"));
    assert_eq!(first.kind, EntryKind::Dir);
    assert_eq!(previewed_name(&state), Some("d1"));
    assert!(state.preview().expect("shown").content.is_none());
    // Nothing changed, nothing asked again.
    assert_eq!(state.follow_preview(), []);

    press(&mut state, &special(Key::DownArrow), NONE);
    let second = the_preview(&state.follow_preview());
    assert_eq!(second.path, folder("a").join("a.txt").expect("a name"));
    assert_eq!(second.kind, EntryKind::File);
    assert!(second.generation > first.generation);
    // The answer for the folder came late: it is dropped.
    state.previewed(
        Previewed {
            generation: first.generation,
            content: holding(3, None),
        },
        Instant::now(),
    );
    assert_eq!(state.preview().expect("shown").content, None);
    let text = PreviewContent::Plain;
    state.previewed(
        Previewed {
            generation: second.generation,
            content: text.clone(),
        },
        Instant::now(),
    );
    let shown = state.preview().expect("shown");
    assert_eq!(shown.content, Some(&text));
    assert_eq!(shown.generation, second.generation);

    // The other pane gets the keys: its cursor's item shows.
    press(&mut state, &special(Key::Tab), NONE);
    let other = the_preview(&state.follow_preview());
    assert_eq!(other.path, folder("b").join("x.jpg").expect("a name"));
    assert_eq!(previewed_name(&state), Some("x.jpg"));
}

#[test]
fn nothing_is_asked_while_neither_the_panel_nor_quick_look_shows() {
    let mut state = ready(mixed(), vec![]);
    press(&mut state, &special(Key::DownArrow), NONE);
    assert_eq!(state.follow_preview(), []);
    assert!(state.preview().is_none());
    // Shown, then hidden while its request is under way: the request stops.
    press(&mut state, "p", ALT);
    the_preview(&state.follow_preview());
    press(&mut state, "p", ALT);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert!(state.preview().is_none());
    // Shown again, the item is asked for anew.
    press(&mut state, "p", ALT);
    the_preview(&state.follow_preview());
}

#[test]
fn an_empty_folder_shows_nothing_and_a_link_shows_its_facts_without_a_worker() {
    let (state, effects) = with_panel(vec![], vec![]);
    assert_eq!(effects, []);
    assert!(state.preview().is_none());

    let link = Entry::new("바로 가기", EntryKind::Symlink);
    let (mut state, effects) = with_panel(vec![file("a.txt"), link], vec![]);
    the_preview(&effects);
    // To the link while the file's request is under way: it stops, and the link shows at once.
    press(&mut state, &special(Key::DownArrow), NONE);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert_eq!(
        state.preview().expect("shown").content,
        Some(&PreviewContent::Plain)
    );
}

#[test]
fn a_file_that_changes_is_previewed_again() {
    let (mut state, effects) = with_panel(vec![file("log.txt")], vec![]);
    let first = the_preview(&effects);
    let generation = state.panes()[LEFT].active_tab().generation();
    let mut grown = file("log.txt");
    grown.size = 4_096;
    grown.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000));
    state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![Change::Upsert(grown)],
    });
    let again = the_preview(&state.follow_preview());
    assert_eq!(again.path, first.path);
    assert!(again.generation > first.generation);
    assert_eq!(state.preview().expect("shown").entry.size, 4_096);
    // Hidden items shown: a folder counts its items anew.
    let (mut state, effects) = with_panel(vec![dir("d")], vec![]);
    let before = the_preview(&effects);
    press(&mut state, "h", CTRL);
    let after = the_preview(&state.follow_preview());
    assert!(!before.filter.show_hidden && after.filter.show_hidden);
}

#[test]
fn space_opens_quick_look_and_the_arrows_go_from_file_to_file() {
    let mut state = ready(mixed(), vec![]);
    press(&mut state, " ", NONE).expect("Space is quick look");
    assert!(state.quick_look_open());
    // Without the panel too it asks for the item: the folder the list's cursor is on.
    let first = the_preview(&state.follow_preview());
    assert_eq!(first.kind, EntryKind::Dir);

    let step = |state: &mut AppState, key: QuickLookKey| {
        let mut effects = state.quick_look_key(key);
        effects.extend(state.follow_preview());
        (cursor(state, LEFT), effects)
    };
    // → past the folders, each file alone selected, the list scrolled to it.
    let (row, effects) = step(&mut state, QuickLookKey::Next);
    assert_eq!(row, Some(1));
    assert!(effects.contains(&Effect::ScrollTo { side: LEFT, row: 1 }));
    assert_eq!(selected(&state, LEFT), [1]);
    assert_eq!(previewed_name(&state), Some("a.txt"));
    assert_eq!(step(&mut state, QuickLookKey::Next).0, Some(3));
    assert_eq!(step(&mut state, QuickLookKey::Next).0, Some(4));
    // The last file stays.
    let (row, effects) = step(&mut state, QuickLookKey::Next);
    assert_eq!((row, effects), (Some(4), vec![]));
    assert_eq!(step(&mut state, QuickLookKey::Previous).0, Some(3));
    assert_eq!(step(&mut state, QuickLookKey::Previous).0, Some(1));
    // Before the first file there is only a folder.
    assert_eq!(step(&mut state, QuickLookKey::Previous).0, Some(1));
    assert!(state.quick_look_open());

    state.quick_look_key(QuickLookKey::Close);
    assert!(!state.quick_look_open());
    // Without the panel nothing shows any more; what is asked stops.
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    // Space opens it again, and Space (the key that opened it, from the menu too) closes it.
    press(&mut state, " ", NONE);
    assert!(state.quick_look_open());
    state.key(Command::QuickLook, NONE, Paging::rows(10), Instant::now());
    assert!(!state.quick_look_open());
}

/// A picture whose pixels are `width` wide, or an animation: a frame for each of `frames`.
fn image(width: u32, frames: &[u32]) -> PreviewContent {
    let pixels = |width| slint::SharedPixelBuffer::new(width, 1);
    PreviewContent::Image(PreviewImage {
        pixels: pixels(width),
        width,
        height: 1,
        frames: frames
            .iter()
            .map(|width| (pixels(*width), Duration::from_millis(100)))
            .collect(),
    })
}

/// The request for the frames of the item `request` was for.
fn frames_of(request: &PreviewRequest) -> PreviewRequest {
    PreviewRequest {
        ask: Ask::Motion,
        ..request.clone()
    }
}

#[test]
fn quick_look_moves_an_animation_and_stops_it_when_closed() {
    let left = vec![file("a.gif"), file("b.jpg"), file("c.png")];
    let (mut state, effects) = with_panel(left, vec![]);
    let now = Instant::now();
    let answer = |state: &mut AppState, to: &PreviewRequest, content| {
        let generation = to.generation;
        state.previewed(
            Previewed {
                generation,
                content,
            },
            now,
        );
        state.follow_preview()
    };
    let shown = |state: &AppState| match state.preview().map(|shown| (shown.content, shown.frame)) {
        Some((Some(PreviewContent::Image(image)), frame)) => (image.frames.len(), frame),
        other => panic!("no picture: {other:?}"),
    };
    // The panel shows it still.
    let gif = the_preview(&effects);
    assert_eq!(gif.ask, Ask::First);
    assert_eq!(answer(&mut state, &gif, image(9, &[])), []);
    assert_eq!(state.preview_frame_due(), None);

    // Quick look asks for its frames, once, and keeps the picture meanwhile.
    press(&mut state, " ", NONE);
    assert_eq!(state.follow_preview(), [Effect::Preview(frames_of(&gif))]);
    assert_eq!(state.follow_preview(), []);
    assert_eq!(shown(&state), (0, 0));
    assert_eq!(answer(&mut state, &gif, image(9, &[9, 8, 7])), []);
    assert_eq!(shown(&state), (3, 0));
    let ms = Duration::from_millis;
    assert_eq!(state.preview_frame_due(), Some(now + ms(100)));
    state.next_preview_frame(now + ms(99));
    assert_eq!(shown(&state), (3, 0));
    for (at, frame) in [(100, 1), (200, 2), (300, 0), (400, 1)] {
        state.next_preview_frame(now + ms(at));
        assert_eq!(shown(&state), (3, frame));
    }

    // Closed, it is the still picture again, and its frames are let go.
    state.quick_look_key(QuickLookKey::Close);
    assert_eq!(state.follow_preview(), []);
    assert_eq!((shown(&state), state.preview_frame_due()), ((0, 0), None));
    // Closed while they are read, that stops, and what comes late is nothing.
    press(&mut state, " ", NONE);
    assert_eq!(state.follow_preview(), [Effect::Preview(frames_of(&gif))]);
    state.quick_look_key(QuickLookKey::Close);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert_eq!(answer(&mut state, &gif, image(9, &[9, 8])), []);
    assert_eq!(shown(&state), (0, 0));

    // A photo that cannot move is not asked again, one that could and does not only once.
    press(&mut state, " ", NONE);
    state.follow_preview();
    state.quick_look_key(QuickLookKey::Next);
    let photo = the_preview(&state.follow_preview());
    assert_eq!(answer(&mut state, &photo, image(5, &[])), []);
    state.quick_look_key(QuickLookKey::Next);
    let png = the_preview(&state.follow_preview());
    let asked = answer(&mut state, &png, image(5, &[]));
    assert_eq!(asked, [Effect::Preview(frames_of(&png))]);
    assert_eq!(answer(&mut state, &png, PreviewContent::Plain), []);
    assert_eq!((shown(&state), state.preview_frame_due()), ((0, 0), None));
}

#[test]
fn a_folder_shows_its_count_and_then_its_size() {
    let (mut state, effects) = with_panel(mixed(), vec![]);
    let first = the_preview(&effects);
    assert_eq!(first.ask, Ask::First);
    let answer = |state: &mut AppState, to: &PreviewRequest, content| {
        let generation = to.generation;
        let previewed = Previewed {
            generation,
            content,
        };
        state.previewed(previewed, Instant::now());
        state.follow_preview()
    };
    // The count shows while the size is counted, which is asked for once.
    let size = the_preview(&answer(&mut state, &first, holding(3, None)));
    let count = ItemCount {
        items: 3,
        more: false,
    };
    assert_eq!(size.ask, Ask::Size(count));
    assert_eq!(
        (size.generation, &size.path),
        (first.generation, &first.path)
    );
    let shown = |state: &AppState| state.preview().and_then(|shown| shown.content.cloned());
    assert_eq!(shown(&state), Some(holding(3, None)));
    assert_eq!(state.follow_preview(), []);
    assert_eq!(answer(&mut state, &size, holding(3, Some(70))), []);
    assert_eq!(shown(&state), Some(holding(3, Some(70))));

    // One that fails leaves the count, and one passed by is stopped.
    press(&mut state, &special(Key::DownArrow), NONE);
    state.follow_preview();
    press(&mut state, &special(Key::DownArrow), NONE);
    let other = the_preview(&state.follow_preview());
    answer(&mut state, &other, holding(1, None));
    assert_eq!(answer(&mut state, &other, PreviewContent::Unavailable), []);
    assert_eq!(shown(&state), Some(holding(1, None)));
    press(&mut state, &special(Key::Home), NONE);
    let again = the_preview(&state.follow_preview());
    the_preview(&answer(&mut state, &again, holding(3, None)));
    press(&mut state, "p", ALT);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
}

/// While the app ends nothing is asked for, and while the tabs' folders rest the count waits for them.
#[test]
fn a_folder_is_counted_again_only_while_the_window_shows() {
    let (mut state, effects) = with_panel(mixed(), vec![]);
    let first = the_preview(&effects);
    let changed = [folder("a").join("d1").unwrap()];
    assert_eq!(state.folder_preview_wakes(), None);
    state.folders_rest = true;
    assert_eq!(state.folder_preview_changed(&changed), None);
    let effects = state.wake_folders();
    let asked: Vec<&PreviewRequest> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Preview(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(asked.len(), 1);
    assert_eq!((&asked[0].path, asked[0].ask), (&first.path, Ask::First));
    assert_eq!(state.folder_preview_wakes(), None);
    state.quitting = true;
    assert_eq!(state.folder_preview_changed(&changed), None);
}

/// What a job did in the folder that shows need not change the folder's own entry: it is counted again.
#[test]
fn a_folder_is_counted_again_when_a_job_changed_what_is_in_it() {
    let (mut state, effects) = with_panel(mixed(), vec![]);
    let answer = |state: &mut AppState, to: &PreviewRequest, content| {
        let generation = to.generation;
        state.previewed(
            Previewed {
                generation,
                content,
            },
            Instant::now(),
        );
        state.follow_preview()
    };
    let size = the_preview(&answer(
        &mut state,
        &the_preview(&effects),
        holding(3, None),
    ));
    assert_eq!(answer(&mut state, &size, holding(3, Some(70))), []);
    let shown = folder("a").join("d1").unwrap();
    // Next to it, and above it.
    for other in [folder("a"), folder("a").join("d2").unwrap()] {
        assert_eq!(state.folder_preview_changed(&[other]), None);
    }
    for changed in [shown.clone(), shown.join("deep").unwrap()] {
        let asked = state.folders_changed(&[changed]);
        let first = the_preview(&asked);
        assert_eq!((&first.path, first.ask), (&shown, Ask::First));
        // It shows as it was until then, and an answer to an older request is none.
        let content = |state: &AppState| state.preview().and_then(|shown| shown.content.cloned());
        assert_eq!(content(&state), Some(holding(3, Some(70))));
        assert_eq!(state.follow_preview(), []);
        assert_eq!(answer(&mut state, &size, holding(9, Some(9))), []);
        assert_eq!(content(&state), Some(holding(3, Some(70))));
        let size = the_preview(&answer(&mut state, &first, holding(4, None)));
        assert_eq!(answer(&mut state, &size, holding(4, Some(80))), []);
        assert_eq!(content(&state), Some(holding(4, Some(80))));
        // As it was, for the next one.
        let back = the_preview(&state.folders_changed(std::slice::from_ref(&shown)));
        let size = the_preview(&answer(&mut state, &back, holding(3, None)));
        assert_eq!(answer(&mut state, &size, holding(3, Some(70))), []);
    }
}

#[test]
fn quick_look_is_the_same_in_every_view_and_with_one_pane() {
    for mode in ViewMode::ALL {
        for dual in [true, false] {
            let mut state = ready(mixed(), mixed());
            if !dual {
                press(&mut state, &special(Key::F12), NONE);
            }
            state.set_view_mode(LEFT, mode);
            press(&mut state, " ", NONE);
            assert!(state.quick_look_open(), "{mode:?} {dual}");
            the_preview(&state.follow_preview());
            state.quick_look_key(QuickLookKey::Next);
            state.follow_preview();
            assert_eq!(cursor(&state, LEFT), Some(1), "{mode:?} {dual}");
            assert_eq!(previewed_name(&state), Some("a.txt"), "{mode:?} {dual}");
            state.quick_look_key(QuickLookKey::Close);
            assert!(!state.quick_look_open(), "{mode:?} {dual}");
        }
    }
}

#[test]
fn nothing_to_look_at_opens_nothing() {
    let mut state = ready(vec![], vec![]);
    press(&mut state, " ", NONE);
    assert!(!state.quick_look_open());
    assert_eq!(state.follow_preview(), []);
}

#[test]
fn quick_look_closes_under_a_window_and_when_the_pane_moves_on() {
    let mut state = ready(mixed(), vec![file("x")]);
    press(&mut state, " ", NONE);
    state.follow_preview();
    // A window over the main window (here the pattern window) closes it.
    press(&mut state, "s", CTRL);
    assert!(state.modal().is_some());
    state.follow_preview();
    assert!(!state.quick_look_open());
    state.dialog_cancelled();

    // The tab goes to another folder.
    press(&mut state, " ", NONE);
    state.follow_preview();
    state.go_to(folder("c"));
    state.follow_preview();
    assert!(!state.quick_look_open());

    // The folder empties under it: nothing to show.
    let mut state = ready(vec![file("only")], vec![]);
    press(&mut state, " ", NONE);
    state.follow_preview();
    let generation = state.panes()[LEFT].active_tab().generation();
    state.loaded(LoadEvent::Changes {
        generation,
        changes: vec![Change::Removed("only".into())],
    });
    state.follow_preview();
    assert!(!state.quick_look_open());
}

#[test]
fn a_space_while_a_name_is_typed_types_and_otherwise_opens_quick_look() {
    let mut state = ready(
        vec![file("my file.txt"), file("my notes.txt"), file("zeta")],
        vec![],
    );
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    // `pane_command` as the controller calls it, with whether a name is being typed then.
    let key = |state: &mut AppState, text: &str, ms: u64| {
        let typing = state.typing(at(ms));
        let command = keys::pane_command(text, NONE, Os::Windows, typing).expect("a key");
        state.key(command, NONE, Paging::rows(10), at(ms));
    };
    key(&mut state, "m", 0);
    key(&mut state, "y", 200);
    assert!(state.typing(at(400)));
    // The space is part of the name: `my n` goes to `my notes.txt`, and nothing opens.
    key(&mut state, " ", 400);
    assert!(!state.quick_look_open());
    key(&mut state, "n", 600);
    assert_eq!(cursor(&state, LEFT), Some(1));
    // After a pause, Space opens quick look.
    assert!(!state.typing(at(1_700)));
    key(&mut state, " ", 1_700);
    assert!(state.quick_look_open());
    state.close_quick_look();

    // Another key ends the name: a Space right after it opens quick look.
    key(&mut state, "z", 2_000);
    assert_eq!(cursor(&state, LEFT), Some(2));
    key(&mut state, &special(Key::UpArrow), 2_100);
    assert!(!state.typing(at(2_200)));
    key(&mut state, " ", 2_200);
    assert!(state.quick_look_open());
}

/// The class of a preview handler.
fn a_handler() -> Handler {
    Handler::of("{A42C2CCB-67D3-46FA-ABE6-7D2F3488C7A3}").expect("a class")
}

/// What a file of a few letters shows.
fn some_text() -> PreviewContent {
    match crate::preview::read_text("a.txt", b"a few letters", true) {
        crate::preview::TextRead::Text(text) => PreviewContent::Text(text),
        other => panic!("no text: {other:?}"),
    }
}

/// A document that `by` draws, of which there is `picture`.
fn drawn(by: Drawer, picture: Option<PreviewContent>, ended: bool) -> PreviewContent {
    let picture = picture.map(|picture| match picture {
        PreviewContent::Image(picture) => picture,
        other => panic!("no picture: {other:?}"),
    });
    PreviewContent::Document(DocumentPreview::Drawn { by, picture, ended })
}

/// The picture in `image(width, &[])`.
fn page(width: u32) -> PreviewImage {
    match image(width, &[]) {
        PreviewContent::Image(picture) => picture,
        other => panic!("no picture: {other:?}"),
    }
}

fn answered(state: &mut AppState, to: &PreviewRequest, content: PreviewContent) -> Vec<Effect> {
    let generation = to.generation;
    let previewed = Previewed {
        generation,
        content,
    };
    state.previewed(previewed, Instant::now());
    state.follow_preview()
}

#[test]
fn a_document_is_drawn_by_its_program_for_as_long_as_it_shows() {
    let left = vec![file("a.docx"), file("b.docx"), file("c.txt")];
    let (mut state, effects) = with_panel(left, vec![]);
    let content = |state: &AppState| state.preview().and_then(|shown| shown.content.cloned());
    let program = || Drawer::Program(a_handler());
    let first = the_preview(&effects);
    let ask = DocumentAsk {
        generation: first.generation,
        path: first.path.clone(),
        handler: a_handler(),
    };
    let show = Effect::Document(DocumentOrder::Show(ask));
    // Once it is known who draws it, that is asked for, once.
    let asked = answered(&mut state, &first, drawn(program(), None, false));
    assert_eq!(asked, std::slice::from_ref(&show));
    assert_eq!(state.follow_preview(), []);
    state.document_news(first.generation, DocumentNews::Picture(page(9)));
    state.document_news(first.generation, DocumentNews::Picture(page(8)));
    let latest = drawn(program(), Some(image(8, &[])), false);
    assert_eq!(content(&state), Some(latest.clone()));
    let turn = Effect::Document(DocumentOrder::Turn(Turn::Pages(1)));
    assert_eq!(state.turn_document(Turn::Pages(1)), [turn]);
    // Quick look shows the same one.
    press(&mut state, " ", NONE);
    assert_eq!(state.follow_preview(), []);
    state.quick_look_key(QuickLookKey::Close);
    assert_eq!(state.follow_preview(), []);

    // A window that waits behind the tray icon keeps no program, not while jobs go on there either;
    // what it drew stays.
    state.background = true;
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert_eq!(state.follow_preview(), []);
    assert_eq!(content(&state), Some(latest));
    state.background = false;
    assert_eq!(state.follow_preview(), [show]);

    // A program that ends leaves its last picture.
    let over = || DocumentNews::Over(PreviewContent::Unavailable);
    state.document_news(first.generation, over());
    let last = drawn(program(), Some(image(8, &[])), true);
    assert_eq!(content(&state), Some(last.clone()));
    // Another item: what comes late of the first is nothing.
    press(&mut state, &special(Key::DownArrow), NONE);
    let second = the_preview(&state.follow_preview());
    state.document_news(first.generation, DocumentNews::Picture(page(7)));
    assert_eq!(content(&state), None);
    answered(&mut state, &second, drawn(program(), None, false));
    // One that never drew it leaves nothing to look at.
    state.document_news(second.generation, over());
    assert_eq!(content(&state), Some(PreviewContent::Unavailable));
    assert_eq!(state.turn_document(Turn::Start), []);
    // Hidden, the panel lets the program go.
    press(&mut state, &special(Key::UpArrow), NONE);
    let again = the_preview(&state.follow_preview());
    answered(&mut state, &again, drawn(program(), None, false));
    press(&mut state, "p", ALT);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
}

#[test]
fn a_document_that_was_let_through_shows_once_the_user_is_back() {
    let (mut state, effects) = with_panel(vec![file("a.docx")], vec![]);
    let first = the_preview(&effects);
    let kept = PreviewContent::Document(DocumentPreview::Withheld(Withheld::Downloaded));
    assert_eq!(answered(&mut state, &first, kept.clone()), []);
    let content = |state: &AppState| state.preview().and_then(|shown| shown.content.cloned());
    // The window comes to the front, or its folder is listed again: it is looked at, and shows as it
    // was until that is done.
    let again = the_preview(&state.window_focused());
    assert_ne!(again.generation, first.generation);
    assert_eq!(state.window_focused(), [], "once at a time");
    assert_eq!(state.follow_preview(), []);
    assert_eq!(content(&state), Some(kept.clone()));
    assert_eq!(answered(&mut state, &again, kept.clone()), []);
    let refreshed = state.refresh(LEFT);
    let again = refreshed.iter().find_map(|effect| match effect {
        Effect::Preview(request) => Some(request.clone()),
        _ => None,
    });
    let again = again.expect("looked at");
    let asked = answered(
        &mut state,
        &again,
        drawn(Drawer::Program(a_handler()), None, false),
    );
    assert!(matches!(
        &asked[..],
        [Effect::Document(DocumentOrder::Show(ask))] if ask.generation == again.generation
    ));
    // One that shows is not looked at again.
    assert_eq!(state.window_focused(), []);
}

#[test]
fn a_letter_that_no_program_draws_shows_what_it_says() {
    let (mut state, effects) = with_panel(vec![file("a.eml")], vec![]);
    let first = the_preview(&effects);
    let program = || drawn(Drawer::Program(a_handler()), None, false);
    answered(&mut state, &first, program());
    let over = DocumentNews::Over(PreviewContent::Unavailable);
    let asked = the_preview(&state.document_news(first.generation, over));
    assert_eq!(
        (asked.ask, asked.generation),
        (Ask::Letters, first.generation)
    );
    assert_eq!(state.follow_preview(), []);
    let text = some_text();
    answered(&mut state, &asked, text.clone());
    assert_eq!(state.preview().and_then(|shown| shown.content), Some(&text));
}

#[test]
fn enter_in_quick_look_opens_a_document_in_its_app() {
    let left = vec![file("a.xlsm"), file("server.key"), file("b.docx")];
    let (mut state, effects) = with_panel(left, vec![]);
    let first = the_preview(&effects);
    answered(
        &mut state,
        &first,
        drawn(Drawer::Program(a_handler()), None, false),
    );
    press(&mut state, " ", NONE);
    let opened = state.quick_look_key(QuickLookKey::View);
    assert!(
        matches!(&opened[..], [Effect::OpenFile(_)]),
        "not as a text: {opened:?}"
    );
    assert!(!state.quick_look_open());
    // One that shows as the text it is opens as that.
    press(&mut state, &special(Key::DownArrow), NONE);
    let key = the_preview(&state.follow_preview());
    answered(&mut state, &key, some_text());
    press(&mut state, " ", NONE);
    let opened = state.quick_look_key(QuickLookKey::View);
    assert_eq!(opened, [Effect::ShowText(key.path)]);
    // Before it is known what it shows, a document is one.
    press(&mut state, &special(Key::DownArrow), NONE);
    the_preview(&state.follow_preview());
    press(&mut state, " ", NONE);
    let opened = state.quick_look_key(QuickLookKey::View);
    assert!(matches!(&opened[..], [Effect::OpenFile(_)]), "{opened:?}");
}

#[test]
fn the_system_draws_the_first_page_of_a_document() {
    let left = vec![file("a.pages"), file("b.pages")];
    let (mut state, effects) = with_panel(left, vec![]);
    let first = the_preview(&effects);
    let unknown = || drawn(Drawer::System, None, false);
    let asked = the_preview(&answered(&mut state, &first, unknown()));
    assert_eq!((asked.ask, asked.generation), (Ask::Page, first.generation));
    assert_eq!(answered(&mut state, &asked, image(6, &[])), []);
    let content = state.preview().expect("shown").content.cloned();
    let page = drawn(Drawer::System, Some(image(6, &[])), false);
    assert_eq!(content, Some(page));
    // There is only that page.
    assert_eq!(state.turn_document(Turn::Steps(1)), []);
    // One that it cannot draw.
    press(&mut state, &special(Key::DownArrow), NONE);
    let second = the_preview(&state.follow_preview());
    answered(&mut state, &second, unknown());
    answered(&mut state, &second, PreviewContent::Plain);
    let content = state.preview().expect("shown").content.cloned();
    assert_eq!(content, Some(PreviewContent::Unavailable));
}

#[test]
fn a_file_stored_online_only_is_not_opened() {
    let mut online = file("클라우드.docx");
    online.attributes |= Attributes::OFFLINE;
    let (mut state, effects) = with_panel(vec![file("a.txt"), online, dir("d")], vec![]);
    the_preview(&effects);
    // No worker opens it (which would download it): the request before it stops.
    press(&mut state, &special(Key::DownArrow), NONE);
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert_eq!(
        state.preview().expect("shown").content,
        Some(&PreviewContent::OnlineOnly)
    );
    // A folder is counted as ever.
    press(&mut state, &special(Key::DownArrow), NONE);
    assert_eq!(the_preview(&state.follow_preview()).kind, EntryKind::Dir);
}

#[test]
fn a_click_or_another_pane_ends_the_name_being_typed() {
    let mut state = ready(
        vec![file("apple"), file("banana"), file("cherry")],
        vec![file("x")],
    );
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let typed = |state: &mut AppState, text: &str, ms: u64| {
        let command = Command::TypeToSelect(text.to_owned());
        state.key(command, NONE, Paging::rows(10), at(ms));
    };
    typed(&mut state, "a", 0);
    assert!(state.typing(at(100)));
    // A click on a row: a Space right after it opens quick look.
    state.press_row(LEFT, 2, false, false);
    state.release_row(LEFT, 2);
    assert!(!state.typing(at(200)));
    let command = keys::pane_command(" ", NONE, Os::Windows, state.typing(at(200)));
    assert_eq!(command, Some(Command::QuickLook));
    state.key(Command::QuickLook, NONE, Paging::rows(10), at(200));
    assert!(state.quick_look_open());
    state.close_quick_look();

    // A click that gives the other pane the keys ends it too, in both panes.
    typed(&mut state, "b", 1_000);
    assert!(state.typing(at(1_100)));
    state.activate(RIGHT);
    assert!(!state.typing(at(1_100)));
    state.activate(LEFT);
    assert!(!state.typing(at(1_100)));
}

#[test]
fn the_panel_is_a_fifth_of_the_window_and_hides_in_a_narrow_one() {
    assert_eq!(preview_width(900.0), None);
    assert_eq!(preview_width(999.0), None);
    assert_eq!(preview_width(1000.0), Some(200.0));
    assert_eq!(preview_width(1280.0), Some(256.0));
    assert_eq!(preview_width(1800.0), Some(360.0));
    assert_eq!(preview_width(2560.0), Some(360.0));
}

#[test]
fn a_window_too_narrow_hides_the_panel_and_keeps_its_setting() {
    let (mut state, effects) = with_panel(mixed(), vec![]);
    the_preview(&effects);
    // Too narrow: the panel hides, what it asked for stops, and a notice says why.
    let notice = Effect::Notice(words::preview_no_room().to_owned());
    assert_eq!(
        state.set_preview_cramped(true),
        std::slice::from_ref(&notice)
    );
    assert!(state.layout().preview);
    assert!(!state.preview_panel_shows());
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    assert!(state.preview().is_none());
    // Quick look still shows.
    press(&mut state, " ", NONE);
    the_preview(&state.follow_preview());
    state.close_quick_look();
    assert_eq!(state.follow_preview(), [Effect::StopPreview]);
    // Wide again, it shows and asks again; narrow again, the notice does not come twice.
    assert_eq!(state.set_preview_cramped(false), []);
    the_preview(&state.follow_preview());
    assert_eq!(state.set_preview_cramped(true), []);
    // Turned on by the user in a narrow window, it says so each time: the user asked for it.
    let mut state = ready(mixed(), vec![]);
    assert_eq!(state.set_preview_cramped(true), []);
    assert_eq!(press(&mut state, "p", ALT), Some(vec![notice.clone()]));
    assert!(state.layout().preview);
    assert_eq!(state.follow_preview(), []);
    // Off: nothing to say. On again (the key, or the menu, which runs the same command): told
    // again.
    assert_eq!(press(&mut state, "p", ALT), Some(vec![]));
    assert_eq!(press(&mut state, "p", ALT), Some(vec![notice]));
    // The window hiding it again by itself has said it once already.
    assert_eq!(state.set_preview_cramped(false), []);
    assert_eq!(state.set_preview_cramped(true), []);
}
