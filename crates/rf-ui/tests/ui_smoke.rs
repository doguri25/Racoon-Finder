//! Headless checks of the Slint screens (no window system needed).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, ElementRoot};
// The input method's composition has no public event; Slint's own backends send it this way.
use i_slint_core::input::{InternalKeyEvent, KeyEventType};
use rf_ai::{BadKeyText, Checked, Service, Trouble};
use rf_core::{Cloud, Entry, EntryKind, Facts, Missing, Moment, Os, Tag, TagColor, VPath};
use rf_platform::shell::WindowPoint;
use rf_platform::{DiskId, DiskSpace, KnownFolder};
use rf_ui::batch::{Batch, BatchModels, Chosen, Given, Look, Planned, RuleKind, plan, plan_given};
use rf_ui::facts::{Known, Stamp, Told};
use rf_ui::i18n::{Lang, Localizer, OS_ARG, os_arg, speaking};
use rf_ui::keys::{Mods, PanelKey, batch_key};
use rf_ui::loader::LoadEvent;
use rf_ui::marks::{Item, Rows, ShownLines, Tones};
use rf_ui::pane::Pane;
use rf_ui::places::{FoundPlaces, Place, PlaceKind};
use rf_ui::selection::Selection;
use rf_ui::settings::{AiSettings, Density, FontScale, NeverList, ThemeChoice};
use rf_ui::state::{
    AiTask, AppState, ArchiveWays, Column, DEFAULT_THUMB_SIZE, DropSpot, Effect, FolderView, Hover,
    Layout, MAX_THUMB_SIZE, MIN_THUMB_SIZE, MenuFacts, ShownColumn, TreeMode, ViewMode, WornChip,
    grid_shape,
};
use rf_ui::stickers::{Change, Label, LabelChange, Stickers, Tag as StickerTag, Targets};
use rf_ui::theme;
use rf_ui::tree::Tree;
use rf_ui::ui_bridge::{self, FileRows, PaneModels, RecentBlock, RecentFolder, RowSlot, TreeRows};
use rf_ui::{
    CompareChoice, CompareDoes, CompareKind, CompareRow, CompareSign, CompareWindow, ConfirmView,
    ConflictView, ConvertView, DialogKind, DocumentPlace, DragPointer, DropPlace, DupsChoice,
    DupsKeys, DupsRow, DupsWindow, ErrorView, FactRow, FileRow, FolderMenuRow, FolderMenuView,
    HashRowView, HistoryRowView, IconLines, ItemMenu, JobGraph, JobRowView, LabelNamesView,
    LinkEntry, MainWindow, MenuPlace, MessageView, NameView, PackView, PaneView, PasswordView,
    PatternView, PdfArea, PdfHeadingView, PdfPageView, PdfPicture, PdfSmallView, PdfWindow,
    PhotoAct, PhotoFact, PhotoWindow, PickTarget, PickView, Playback, PlayerView, PreflightView,
    PreviewKind, PreviewLine, PreviewView, PropertiesView, RecentRowView, RecoveryView, SearchView,
    StatusFit, TagChipView, TagsView, TextLineView, TextWindow, Theme, UsageKeys, UsageKind,
    UsageRow, UsageTile, UsageWindow, VisitEntry,
};
use rf_vfs::VisibilityFilter;
use slint::language::DragAction;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, WindowAdapter, WindowEvent};
use slint::{Color, ComponentHandle, LogicalPosition, LogicalSize, Model, ModelRc, SharedString};

/// A shown main window at the default size, on the testing backend.
fn window() -> MainWindow {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_main_window().expect("MainWindow builds");
    window.window().set_size(LogicalSize::new(1280.0, 800.0));
    // As the controller wires it: the status lines take as many parts as their panes are wide.
    window
        .global::<StatusFit<'_>>()
        .on_fit(|parts, cells| ui_bridge::fit_status(&parts, cells).into());
    window.show().expect("the window shows");
    window
}

fn entry(name: &str, kind: EntryKind, size: u64) -> Entry {
    let mut entry = Entry::new(name, kind);
    entry.size = size;
    entry
}

/// A pane at a temporary folder that has listed `entries`.
fn listed_pane(entries: Vec<Entry>) -> Pane {
    let folder = VPath::local(std::env::temp_dir().join("listed")).expect("a local path");
    let (mut pane, request) = Pane::new(folder, VisibilityFilter::default());
    pane.handle(LoadEvent::Listed {
        generation: request.generation,
        entries,
    });
    pane
}

/// The root of the system's drive, which `VPath::local` takes on every system (`C:\` on
/// Windows, where a bare `\` names no drive, and `/` elsewhere), and the sidebar name
/// `places::drives` gives it.
fn system_drive() -> (VPath, String) {
    if cfg!(windows) {
        let root = VPath::local(r"C:\").expect("the root is local");
        (root, rf_ui::words::drive_letter('C'))
    } else {
        let root = VPath::local("/").expect("the root is local");
        (root, rf_ui::words::system_disk().to_owned())
    }
}

/// The elements whose accessible label is `label` and whose role is `role` (a text's label
/// is its text, so a button's label is often on its text too).
fn labelled(window: &MainWindow, label: &str, role: AccessibleRole) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|element| element.accessible_role() == Some(role))
        .collect()
}

/// What the screens say themselves of the themes is what Rust says: which of them change with the
/// system's own colors, and where the two thin beams of light run.
#[test]
fn the_screens_know_the_themes_as_rust_does() {
    use rf_ui::light::paint::BEAMS;

    let window = window();
    let theme = window.global::<Theme<'_>>();
    for (number, choice) in ThemeChoice::ALL.into_iter().enumerate() {
        let number = i32::try_from(number).expect("a small number");
        assert_eq!(
            theme.invoke_follows_system(number),
            choice.follows_system(),
            "{choice:?}"
        );
    }
    let drawn: Vec<f32> = window.get_beams().iter().collect();
    let painted: Vec<f32> = BEAMS.iter().flatten().flat_map(|&(x, y)| [x, y]).collect();
    assert_eq!(drawn, painted);
}

/// The tokens the theme `choice` (the numbers of `theme-choice`) shows in the windows of the
/// tests, where the system's widgets are light: high contrast as this system is set.
fn tokens_of(choice: i32) -> theme::Tokens {
    let choice = match choice {
        1 => ThemeChoice::Light,
        2 => ThemeChoice::Dark,
        3 => ThemeChoice::HighContrast,
        _ => ThemeChoice::System,
    };
    theme::builtin(choice, false, rf_platform::desktop::high_contrast())
}

#[test]
fn the_notice_window_shows_the_theme_it_is_given() {
    i_slint_backend_testing::init_no_event_loop();
    for choice in [1, 2, 3, 0] {
        let notice = ui_bridge::new_notice_window().expect("NoticeWindow builds");
        ui_bridge::follow_theme(&notice);
        notice.set_theme_choice(choice);
        notice.invoke_show_theme();
        notice.show().expect("the notice shows");
        assert_eq!(
            ui_bridge::shown_theme(&notice),
            tokens_of(choice),
            "{choice}"
        );
        notice.hide().expect("the notice hides");
    }
}

/// A window shows the light theme's tokens until Rust gives it its theme's: the values of
/// theme.slint are those of themes/light.toml.
#[test]
fn main_window_builds_with_theme() {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_main_window().expect("MainWindow builds");
    assert_eq!(
        ui_bridge::shown_theme(&window),
        theme::Builtin::Light.tokens()
    );
    for tokens in theme::Builtin::ALL.map(theme::Builtin::tokens) {
        ui_bridge::show_theme(&window, &tokens);
        // The window keeps what it draws of the light, not the theme's own colors of it.
        let drawn = theme::Tokens {
            light: None,
            ..tokens
        };
        assert_eq!(ui_bridge::shown_theme(&window), drawn);
    }
    let theme = window.global::<Theme<'_>>();
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    assert!(theme.get_dark());
    assert_eq!(theme.get_bg(), Color::from_rgb_u8(0x15, 0x17, 0x1A));
    assert_eq!(theme.get_accent(), Color::from_rgb_u8(0xB8, 0x73, 0x8B));
    assert_eq!(theme.get_selection(), Color::from_rgb_u8(0x3F, 0x32, 0x3B));
}

/// Each window takes its theme as it asks (`Theme.pick`): 시스템 설정 따르기, 밝게, 어둡게 and
/// 고대비 show at once in the main window, the job panel's own window and the notice window
/// alike, with no restart (THEME-09).
#[test]
fn a_theme_chosen_shows_at_once_in_every_window() {
    let window = window();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    let notice = ui_bridge::new_notice_window().expect("NoticeWindow builds");
    ui_bridge::follow_theme(&window);
    ui_bridge::follow_theme(&own);
    ui_bridge::follow_theme(&notice);
    own.show().expect("the job window shows");
    notice.show().expect("the notice shows");
    // From each theme of its own back to the system's, too (어둡게 → 시스템, 고대비 → 시스템).
    for choice in [2, 0, 3, 0, 1, 0, 3, 2] {
        window.set_theme_choice(choice);
        own.set_theme_choice(choice);
        notice.set_theme_choice(choice);
        slint::platform::update_timers_and_animations();
        let tokens = tokens_of(choice);
        assert_eq!(ui_bridge::shown_theme(&window), tokens, "main {choice}");
        assert_eq!(ui_bridge::shown_theme(&own), tokens, "job window {choice}");
        assert_eq!(ui_bridge::shown_theme(&notice), tokens, "notice {choice}");
    }
    // Asked again with the same theme (as the window comes to the front), nothing changes.
    window.invoke_show_theme();
    assert_eq!(ui_bridge::shown_theme(&window), tokens_of(2));
    // The density and the size of text (THEME-07) show at once in every window too, with the
    // theme as it is, and back to 보통 and 100 % the theme's own tokens.
    for (density, percent, look) in [
        (2, 130, (Density::Roomy, FontScale::Largest)),
        (0, 90, (Density::Compact, FontScale::Smaller)),
        (0, 115, (Density::Compact, FontScale::Larger)),
        (1, 100, (Density::Normal, FontScale::Normal)),
    ] {
        for (name, tokens) in [
            ("main", {
                window.set_density(density);
                window.set_font_scale(percent);
                slint::platform::update_timers_and_animations();
                ui_bridge::shown_theme(&window)
            }),
            ("job window", {
                own.set_density(density);
                own.set_font_scale(percent);
                slint::platform::update_timers_and_animations();
                ui_bridge::shown_theme(&own)
            }),
            ("notice", {
                notice.set_density(density);
                notice.set_font_scale(percent);
                slint::platform::update_timers_and_animations();
                ui_bridge::shown_theme(&notice)
            }),
        ] {
            assert_eq!(
                tokens,
                theme::scaled(tokens_of(2), look.0, look.1),
                "{name} {look:?}"
            );
        }
    }
    assert_eq!(ui_bridge::shown_theme(&window), tokens_of(2));
    own.hide().expect("hidden");
    notice.hide().expect("hidden");
}

/// The screens reckon a line of text with the share Rust's floor of the rows does
/// (`Theme.line`, `theme::line`).
#[test]
fn the_screens_reckon_a_line_of_text_as_rust_does() {
    let window = window();
    let shown = window.global::<Theme<'_>>();
    for size in [
        8.0, 11.0, 12.0, 13.0, 14.0, 15.5, 16.0, 18.0, 20.0, 26.0, 72.0,
    ] {
        assert_eq!(shown.invoke_line(size), theme::line(size), "{size}");
    }
}

#[test]
fn pane_view_shows_rows_from_the_model() {
    let window = window();
    let mut pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("notes.txt", EntryKind::File, 3100),
        entry("설계안.pdf", EntryKind::File, 1_258_291),
    ]);
    {
        let tab = pane.active_tab_mut();
        let (selection, rows) = tab.selection_mut();
        selection.click(1, rows);
        selection.toggle(2, rows);
    }
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));

    let view = window.get_left_pane();
    assert!(view.active && !view.loading);
    assert_eq!(view.error, "");
    assert_eq!(view.cursor, 2);
    // The parts of the status line, one to a line: the window picks as many as the pane holds.
    assert_eq!(view.status, "2개 선택\n크기 1.2 MB\n항목 3개");
    assert_eq!(view.rows.row_count(), 3);
    let row = view.rows.row_data(2).expect("a third row");
    assert_eq!(
        (row.name.as_str(), row.size.as_str()),
        ("설계안.pdf", "1.2 MB")
    );
    assert!(row.selected);
    let tabs: Vec<_> = view.tabs.iter().collect();
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].title, "listed");
    assert_eq!(
        view.crumbs.iter().last().map(|c| c.label),
        Some("listed".into())
    );

    // The list draws the rows of the model, selected as the model says.
    let rows = labelled(&window, "notes.txt", AccessibleRole::ListItem);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].accessible_item_selected(), Some(true));
    assert_eq!(
        labelled(&window, "docs", AccessibleRole::ListItem)[0].accessible_item_selected(),
        Some(false)
    );

    // A change of the model reaches the list without a new view.
    {
        let tab = pane.active_tab_mut();
        let (selection, _) = tab.selection_mut();
        selection.clear();
    }
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(
        labelled(&window, "notes.txt", AccessibleRole::ListItem)[0].accessible_item_selected(),
        Some(false)
    );
}

/// In a theme with marks (고대비) a selected row has a bar besides its color, and the tab shown
/// a bar along its top; the other themes draw neither (the drop targets have their frames in
/// every theme, and errors their words).
#[test]
fn high_contrast_marks_the_selected_rows_with_a_shape_too() {
    let window = window();
    let mut pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("notes.txt", EntryKind::File, 3100),
        entry("설계안.pdf", EntryKind::File, 1_258_291),
    ]);
    {
        let tab = pane.active_tab_mut();
        let (selection, rows) = tab.selection_mut();
        selection.click(1, rows);
        selection.toggle(2, rows);
    }
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let marks = || ElementHandle::find_by_element_type_name(&window, "SelectedMark").count();
    assert_eq!(marks(), 0, "light");
    ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
    assert_eq!(marks(), 2, "the two selected rows");
    // The bar sits at the start of each selected row, inside it.
    let rows = labelled(&window, "notes.txt", AccessibleRole::ListItem);
    let row_at = rows[0].absolute_position();
    let bars: Vec<_> = ElementHandle::find_by_element_type_name(&window, "SelectedMark")
        .map(|mark| (mark.absolute_position(), mark.size()))
        .collect();
    let bar = bars
        .iter()
        .find(|(at, _)| (at.y - row_at.y).abs() < 0.5)
        .unwrap_or_else(|| panic!("a mark on the row of notes.txt at {row_at:?}: {bars:?}"));
    assert!((bar.0.x - row_at.x).abs() < 0.5, "{bar:?} {row_at:?}");
    {
        let tab = pane.active_tab_mut();
        let (selection, _) = tab.selection_mut();
        selection.clear();
    }
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(marks(), 0, "nothing selected");
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(marks(), 0, "dark");
}

/// In a theme with marks, a cut or a hidden row has a badge on its icon besides its strength,
/// which stays readable (the theme's `dim-cut` and `dim-hidden`), and a control that cannot be
/// used now has a dashed frame besides its dimmer color.
#[test]
fn high_contrast_badges_cut_and_hidden_rows_and_frames_what_is_off() {
    let window = window();
    let file = |name: &str, cut: bool, hidden: bool| FileRow {
        name: name.into(),
        icon: "file".into(),
        cut,
        hidden,
        ..FileRow::default()
    };
    let rows = Rc::new(slint::VecModel::from(vec![
        file("cut.txt", true, false),
        file(".hidden", false, true),
        file("both", true, true),
        file("plain.txt", false, false),
    ]));
    window.set_left_pane(PaneView {
        rows: ModelRc::from(rows),
        ..PaneView::default()
    });
    // Each badge's top and side.
    let badges = || -> Vec<(f32, f32)> {
        ElementHandle::find_by_element_type_name(&window, "StateBadge")
            .map(|badge| (badge.absolute_position().y, badge.size().width))
            .collect()
    };
    let frames = || ElementHandle::find_by_element_type_name(&window, "DashedFrame").count();
    let strength = |name: &str| labelled(&window, name, AccessibleRole::Text)[0].computed_opacity();
    assert_eq!((badges().len(), frames()), (0, 0), "light");
    assert!((strength("cut.txt") - 0.4).abs() < 0.01);
    assert!((strength(".hidden") - 0.5).abs() < 0.01);
    assert!((strength("plain.txt") - 1.0).abs() < 0.01);

    let high = theme::Builtin::HighContrast.tokens();
    ui_bridge::show_theme(&window, &high);
    // One badge for each of the three dimmed rows, within its own row, and large enough that
    // its glyph reads (at 12 px the crossed eye was a blot).
    let rows_at: Vec<(f32, f32)> = ["cut.txt", ".hidden", "both"]
        .iter()
        .map(|name| {
            let row = labelled(&window, name, AccessibleRole::ListItem).remove(0);
            (row.absolute_position().y, row.size().height)
        })
        .collect();
    let shown = badges();
    assert_eq!(shown.len(), 3, "{shown:?}");
    for (row, height) in rows_at {
        assert!(
            shown
                .iter()
                .any(|(y, side)| *y > row && y + side <= row + height),
            "a badge within the row at {row}: {shown:?}"
        );
    }
    assert!(shown.iter().all(|(_, side)| *side >= 16.0), "{shown:?}");
    assert!((strength("cut.txt") - high.dim_cut).abs() < 0.01);
    assert!((strength(".hidden") - high.dim_hidden).abs() < 0.01);
    // The toolbar of a fresh window has buttons that are off (뒤로, 앞으로, 되돌리기).
    assert!(frames() > 0, "dashed frames on the buttons that are off");
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    assert_eq!((badges().len(), frames()), (0, 0), "dark");
}

/// A row and a tile show the icon that the system has for the item in the place of the line icon
/// (THEME-08): no larger than it is, and with a badge when it is that of what a link leads to. The
/// preview, quick look and the properties window do too.
#[test]
fn the_systems_icon_shows_in_the_place_of_the_line_icon() {
    let window = window();
    let image = |side| slint::Image::from_rgba8(slint::SharedPixelBuffer::new(side, side));
    let file = |name: &str, side: u32, badge: bool| FileRow {
        name: name.into(),
        icon: "file".into(),
        own_icon: if side == 0 {
            slint::Image::default()
        } else {
            image(side)
        },
        badge,
        ..FileRow::default()
    };
    let rows = Rc::new(slint::VecModel::from(vec![
        file("own.txt", 16, false),
        file("large.txt", 64, false),
        file("link.txt", 16, true),
        file("line.txt", 0, false),
    ]));
    let count = |part: &str| ElementHandle::find_by_element_type_name(&window, part).count();
    let lines = count("Icon");
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::clone(&rows)),
        ..PaneView::default()
    });
    assert_eq!(count("OwnIcon"), 3);
    assert_eq!(count("StateBadge"), 1);
    // The line icon of the one that has no other, and the badge's glyph.
    assert_eq!(count("Icon"), lines + 2);
    // One larger than its place is drawn as large as a small icon is.
    let widths = || -> Vec<f32> {
        let mut icons: Vec<_> = ElementHandle::find_by_element_type_name(&window, "OwnIcon")
            .flat_map(|icon| icon.query_descendants().match_type_name("Image").find_all())
            .map(|image| (image.absolute_position().y, image.size().width))
            .collect();
        icons.sort_by(|a, b| a.0.total_cmp(&b.0));
        icons.into_iter().map(|(_, width)| width).collect()
    };
    assert_eq!(widths(), [16.0, 16.0, 16.0]);
    // Medium icons have room for 48 pixels: the small one is not drawn larger than it is.
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::clone(&rows)),
        mode: 3,
        ..PaneView::default()
    });
    let mut large = widths();
    large.sort_by(f32::total_cmp);
    assert_eq!(large, [16.0, 16.0, 48.0]);

    // The preview.
    window.set_left_pane(PaneView::default());
    window.set_show_preview(true);
    window.set_preview(PreviewView {
        kind: PreviewKind::Plain,
        name: "own.txt".into(),
        icon: "file".into(),
        ..PreviewView::default()
    });
    assert_eq!(count("OwnIcon"), 0);
    window.set_preview_icon(image(64));
    assert_eq!((count("OwnIcon"), count("StateBadge")), (1, 0));
    // It is a link, which only the badge tells.
    window.set_preview_leads_on(true);
    assert_eq!(count("StateBadge"), 1);
    window.set_quick_look(true);
    // Beside its name, and in the middle.
    assert_eq!((count("OwnIcon"), count("StateBadge")), (3, 3));
    window.set_quick_look(false);
    window.set_show_preview(false);
    window.set_properties_icon(image(28));
    window.set_dialog(DialogKind::Properties);
    assert_eq!((count("OwnIcon"), count("StateBadge")), (1, 0));
    window.set_properties_leads_on(true);
    assert_eq!(count("StateBadge"), 1);
}

/// In a theme with marks, the badge of a link and that of a cut or hidden row do not cover one another.
#[test]
fn a_link_that_is_cut_shows_both_badges() {
    let window = window();
    ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
    let row = FileRow {
        name: "link.txt".into(),
        icon: "file".into(),
        own_icon: slint::Image::from_rgba8(slint::SharedPixelBuffer::new(16, 16)),
        badge: true,
        cut: true,
        ..FileRow::default()
    };
    // The details, the small icons, and the large ones.
    for mode in [0, 2, 4] {
        window.set_left_pane(PaneView {
            rows: ModelRc::new(slint::VecModel::from(vec![row.clone()])),
            mode,
            ..PaneView::default()
        });
        let badges: Vec<_> = ElementHandle::find_by_element_type_name(&window, "StateBadge")
            .map(|badge| {
                let (at, size) = (badge.absolute_position(), badge.size());
                let half = size.width / 2.0;
                (at.x + half, at.y + half, half)
            })
            .collect();
        let [one, other] = badges[..] else {
            panic!("{mode}: {badges:?}");
        };
        let apart = (one.0 - other.0).hypot(one.1 - other.1);
        assert!(apart >= one.2 + other.2 - 1.0, "{mode}: {badges:?}");
    }
}

/// In a theme with marks, the column of the second sort key has a "2" by its arrow besides the
/// arrow's fainter color; the other themes draw none.
#[test]
fn high_contrast_numbers_the_second_sort_key() {
    let window = window();
    // Sorted by size first, then by name: the name's head has the second arrow.
    window.set_left_pane(PaneView {
        sort_key: 1,
        then_key: 0,
        ..PaneView::default()
    });
    let seconds = || ElementHandle::find_by_element_type_name(&window, "SecondKeyMark").count();
    assert_eq!(seconds(), 0, "light");
    ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
    assert_eq!(seconds(), 1, "the name's head");
    // It sits in the name's head.
    let head = labelled(&window, "이름", AccessibleRole::Button).remove(0);
    let (at, size) = (head.absolute_position(), head.size());
    let mark = ElementHandle::find_by_element_type_name(&window, "SecondKeyMark")
        .next()
        .expect("the mark");
    let mark_at = mark.absolute_position();
    assert!(mark_at.x >= at.x && mark_at.x + mark.size().width <= at.x + size.width);
    assert!(mark_at.y >= at.y && mark_at.y + mark.size().height <= at.y + size.height);
    // Sorted by one key only: none.
    window.set_left_pane(PaneView {
        sort_key: 1,
        then_key: -1,
        ..PaneView::default()
    });
    assert_eq!(seconds(), 0, "one key");
    window.set_left_pane(PaneView {
        sort_key: 1,
        then_key: 0,
        ..PaneView::default()
    });
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    assert_eq!(seconds(), 0, "dark");
}

/// In a theme with marks, a recent folder that is gone has a badge on its icon besides its faint
/// color; one that is there has none, and the other themes draw none.
#[test]
fn high_contrast_badges_a_recent_folder_that_is_gone() {
    let (window, _calls, tree_rows) = drop_window();
    let (state, _places) = favorites_state();
    tree_rows.set_recent(RecentBlock {
        folded: false,
        folders: ["r1", "r2"]
            .into_iter()
            .map(|label| RecentFolder {
                label: label.to_owned(),
                place: "/tmp".to_owned(),
                missing: label == "r2",
                selected: false,
            })
            .collect(),
        missing_favorites: std::collections::HashSet::new(),
    });
    tree_rows.sync(state.tree(), state.places());
    // The badges within the row of `label`.
    let badges_on = |label: &str| {
        let row = labelled(&window, label, AccessibleRole::ListItem).remove(0);
        let (top, height) = (row.absolute_position().y, row.size().height);
        ElementHandle::find_by_element_type_name(&window, "StateBadge")
            .filter(|badge| {
                let y = badge.absolute_position().y;
                y >= top && y + badge.size().height <= top + height
            })
            .count()
    };
    assert_eq!((badges_on("r1"), badges_on("r2")), (0, 0), "light");
    ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
    assert_eq!((badges_on("r1"), badges_on("r2")), (0, 1), "high contrast");
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    assert_eq!((badges_on("r1"), badges_on("r2")), (0, 0), "dark");
}

/// In high contrast a choice that is off has a dashed frame in the place of its solid one: a
/// file meeting a folder of its name offers no overwrite of any kind. Light and dark draw none.
#[test]
fn high_contrast_frames_the_choices_that_are_off_with_dashes() {
    let window = window();
    window.set_conflict_view(ConflictView {
        can_overwrite: false,
        existing_dir: true,
        newer_hint: "".into(),
        size_hint: "".into(),
        newer_overwrites: false,
        size_overwrites: false,
        ..conflict_view()
    });
    window.set_dialog(DialogKind::Conflict);
    slint::platform::update_timers_and_animations();
    let off = [
        "덮어쓰기",
        "더 새 파일만 덮어쓰기",
        "크기가 다를 때만 덮어쓰기",
    ];
    let on = ["건너뛰기", "이름 바꿔 둘 다 두기"];
    let row = |label: &str| labelled(&window, label, AccessibleRole::RadioButton).remove(0);
    // A dashed frame lies on the row: its place and its size are the row's.
    let framed = |label: &str| {
        let row = row(label);
        let (at, size) = (row.absolute_position(), row.size());
        ElementHandle::find_by_element_type_name(&window, "DashedFrame").any(|frame| {
            let (frame_at, frame_size) = (frame.absolute_position(), frame.size());
            (frame_at.x - at.x).abs() < 0.5
                && (frame_at.y - at.y).abs() < 0.5
                && (frame_size.width - size.width).abs() < 0.5
                && (frame_size.height - size.height).abs() < 0.5
        })
    };
    for label in off {
        assert_eq!(row(label).accessible_enabled(), Some(false), "{label}");
    }
    let none = |theme: &str| {
        for label in off.iter().chain(&on) {
            assert!(!framed(label), "{theme}: {label}");
        }
    };
    none("light");
    ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
    for label in off {
        assert!(framed(label), "a dashed frame on {label}");
    }
    for label in on {
        assert!(!framed(label), "no dashed frame on {label}");
    }
    ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
    none("dark");
}

#[test]
fn a_held_key_reaches_rust_as_repeated() {
    let window = window();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    window.on_key(move |text, _, shift, _, _, repeat| {
        record.borrow_mut().push((text.to_string(), shift, repeat));
        true
    });
    let f4 = SharedString::from(char::from(Key::F4));
    let shift = SharedString::from(char::from(Key::Shift));
    let send = |event| window.window().dispatch_event(event);
    send(WindowEvent::KeyPressed {
        text: shift.clone(),
    });
    send(WindowEvent::KeyPressed { text: f4.clone() });
    send(WindowEvent::KeyPressRepeated { text: f4.clone() });
    send(WindowEvent::KeyPressRepeated { text: f4.clone() });
    send(WindowEvent::KeyReleased { text: f4.clone() });
    send(WindowEvent::KeyReleased { text: shift });
    let f4 = f4.to_string();
    assert_eq!(
        seen.borrow()
            .iter()
            .filter(|(text, _, _)| *text == f4)
            .cloned()
            .collect::<Vec<_>>(),
        [
            (f4.clone(), true, false),
            (f4.clone(), true, true),
            (f4, true, true),
        ]
    );
}

#[test]
fn key_callback_reaches_rust() {
    let window = window();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    window.on_key(move |text, ctrl, shift, alt, meta, _| {
        record
            .borrow_mut()
            .push((text.to_string(), ctrl, shift, alt, meta));
        true
    });

    assert!(window.invoke_key("a".into(), true, false, false, false, false));
    assert_eq!(
        seen.borrow().as_slice(),
        [("a".to_owned(), true, false, false, false)]
    );

    // A key pressed in the window reaches the callback through the window's key scope.
    let down = char::from(Key::DownArrow).to_string();
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: down.clone().into(),
    });
    window.window().dispatch_event(WindowEvent::KeyReleased {
        text: down.clone().into(),
    });
    assert_eq!(
        seen.borrow().last(),
        Some(&(down, false, false, false, false))
    );
}

/// Presses and releases `keys` in order, then releases them in reverse: `[Control, "t"]` is
/// Ctrl+T.
fn chord(window: &MainWindow, keys: &[&str]) {
    for key in keys {
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: (*key).into(),
        });
    }
    for key in keys.iter().rev() {
        window.window().dispatch_event(WindowEvent::KeyReleased {
            text: (*key).into(),
        });
    }
}

#[test]
fn keys_go_to_the_path_field_while_it_is_open() {
    let window = window();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&seen);
    window.on_key(move |text, ctrl, _, _, _, _| {
        record.borrow_mut().push((text.to_string(), ctrl));
        true
    });
    let entered = Rc::new(RefCell::new(None));
    let record = Rc::clone(&entered);
    window.on_path_entered(move |side, text| {
        *record.borrow_mut() = Some((side, text.to_string()));
    });
    let control = char::from(Key::Control).to_string();
    let down = char::from(Key::DownArrow).to_string();
    let enter = char::from(Key::Return).to_string();

    // Without the field, Ctrl+T and Down are shortcuts.
    chord(&window, &[&control, "t"]);
    chord(&window, &[&down]);
    let shortcuts: Vec<_> = seen
        .borrow_mut()
        .drain(..)
        .filter(|(text, _)| *text != control)
        .collect();
    assert_eq!(shortcuts, [("t".to_owned(), true), (down.clone(), false)]);

    let mut view = window.get_right_pane();
    view.path_text = "/start".into();
    window.set_right_pane(view);
    window.invoke_edit_path(1);
    // The field takes the text; the keys it does not use are not shortcuts while it is open.
    chord(&window, &["x"]);
    chord(&window, &[&control, "t"]);
    chord(&window, &[&down]);
    assert_eq!(seen.borrow().as_slice(), []);
    chord(&window, &[&enter]);
    // The field had the whole path selected, so the typed text replaced it.
    assert_eq!(*entered.borrow(), Some((1, "x".to_owned())));
    assert_eq!(seen.borrow().as_slice(), []);
}

/// The end of the name of each `›` of a path row: "‘docs’ 하위 폴더".
const SUBFOLDERS: &str = "하위 폴더";

/// A list of the address bar with `rows`, the cursor on row `cursor` (-1 for none) and `note`
/// under them.
fn folder_menu(rows: &[&str], cursor: i32, note: &str) -> FolderMenuView {
    let rows: Vec<FolderMenuRow> = rows
        .iter()
        .map(|row| FolderMenuRow {
            name: (*row).into(),
            link: false,
        })
        .collect();
    FolderMenuView {
        open: true,
        rows: ModelRc::new(slint::VecModel::from(rows)),
        cursor,
        note: note.into(),
        pending: false,
    }
}

/// Presses and releases the left button at `(x, y)` of the window.
fn click_at(window: &MainWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = slint::platform::PointerEventButton::Left;
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
}

#[test]
fn a_pieces_chevron_asks_for_its_folders_and_the_list_takes_clicks() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&calls);
    window.on_subfolders_clicked(move |side, index| {
        record.borrow_mut().push(format!("clicked {side} {index}"));
    });
    let record = Rc::clone(&calls);
    window.on_subfolder_chosen(move |index| record.borrow_mut().push(format!("chosen {index}")));
    let record = Rc::clone(&calls);
    window.on_subfolders_dismissed(move || record.borrow_mut().push("dismissed".to_owned()));
    let pane = listed_pane(vec![]);
    let models = PaneModels::default();
    let view = models.view(&pane, true);
    let labels: Vec<String> = view.crumbs.iter().map(|crumb| crumb.label.into()).collect();
    let pieces = labels.len();
    window.set_right_pane(view);
    // A row too long for the pane puts its last piece at its end once the window has run its
    // change handlers (its pieces' places come out of the layout), as it does before it draws.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::ZERO);
    // The buttons of the right pane's path row, as it shows them: its pieces (the "…" one
    // named for the folder it stands for) and their `›`s.
    let path_row = || {
        let right = labelled(&window, "오른쪽 패널", AccessibleRole::Groupbox).remove(0);
        let row = right
            .query_descendants()
            .match_accessible_role(AccessibleRole::Groupbox)
            .match_predicate(|group| group.accessible_label().as_deref() == Some("경로"))
            .find_first()
            .expect("the path row");
        let (chevrons, shown): (Vec<_>, Vec<_>) = row
            .query_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .into_iter()
            .partition(|button| {
                button
                    .accessible_label()
                    .is_some_and(|label| label.ends_with(SUBFOLDERS))
            });
        (chevrons, shown)
    };
    let name = |button: &ElementHandle| button.accessible_label().unwrap_or_default().to_string();
    // Each piece the row shows has a `›` after it, named for its folder, the last one for the
    // pane's own. A long path (the temporary folder of macOS or Windows) shows only its last
    // pieces, after a "…" piece that stands for the folder before them.
    let (chevrons, shown) = path_row();
    assert!(
        !shown.is_empty() && shown.len() <= pieces,
        "{} of {pieces}",
        shown.len()
    );
    let first = pieces - shown.len();
    assert_eq!(shown.iter().map(name).collect::<Vec<_>>(), labels[first..]);
    assert_eq!(
        chevrons.iter().map(name).collect::<Vec<_>>(),
        labels[first..]
            .iter()
            .map(|label| format!("‘{label}’ {SUBFOLDERS}"))
            .collect::<Vec<_>>()
    );
    let last = path_row().0.pop().expect("the last piece's chevron");
    assert_eq!(
        last.accessible_label().as_deref(),
        Some("‘listed’ 하위 폴더")
    );
    last.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        [format!("clicked 1 {}", pieces - 1)]
    );

    // The list Rust gives shows under it, with the keys' row and the note; a click on a row
    // chooses it.
    window.set_subfolders(folder_menu(&["docs", "src"], 1, "외 3개"));
    // A page of it is the rows it shows.
    assert_eq!(window.get_subfolders_page(), 2);
    let row = |name: &str| labelled(&window, name, AccessibleRole::ListItem).remove(0);
    assert_eq!(row("docs").accessible_item_selected(), Some(false));
    assert_eq!(row("src").accessible_item_selected(), Some(true));
    assert_eq!(labelled(&window, "외 3개", AccessibleRole::Text).len(), 1);
    let (chevron, docs) = (last.absolute_position(), row("docs").absolute_position());
    assert!(
        docs.y > chevron.y,
        "the list is under the chevron: {docs:?} {chevron:?}"
    );
    row("src").mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["chosen 1"]
    );

    // A press anywhere else closes it.
    click_at(&window, 40.0, 780.0);
    click_at(&window, 1000.0, 600.0);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["dismissed", "dismissed"]
    );
    // A long list shows ten rows, a page.
    let many: Vec<String> = (1..=25).map(|n| format!("여행 {n}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    window.set_subfolders(folder_menu(&many, -1, ""));
    assert_eq!(window.get_subfolders_page(), 10);
    // So do the keys leaving the panes (here for the filter box).
    window.invoke_focus_filter();
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["dismissed"]
    );
    // Closed, it takes no click.
    window.set_subfolders(FolderMenuView::default());
    click_at(&window, 1000.0, 600.0);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());
}

#[test]
fn the_path_field_asks_for_completions_and_takes_the_lists_keys() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&calls);
    window.on_path_edited(move |side, text| {
        record.borrow_mut().push(format!("edited {side} {text}"));
    });
    let record = Rc::clone(&calls);
    window.on_completion_step(move |side, delta| {
        record.borrow_mut().push(format!("step {side} {delta}"));
    });
    let record = Rc::clone(&calls);
    window.on_path_completed(move |side, text| {
        record.borrow_mut().push(format!("complete {side} {text}"));
        "/srv/docs/".into()
    });
    let record = Rc::clone(&calls);
    window.on_completion_dismissed(move |side| {
        record.borrow_mut().push(format!("dismissed {side}"));
    });
    let record = Rc::clone(&calls);
    window.on_completion_chosen(move |side, index| {
        record.borrow_mut().push(format!("chosen {side} {index}"));
    });
    let record = Rc::clone(&calls);
    window.on_path_entered(move |side, text| {
        record.borrow_mut().push(format!("entered {side} {text}"));
    });
    let record = Rc::clone(&calls);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(format!("key {text}"));
        true
    });
    let taken = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    let key = |k: Key| char::from(k).to_string();
    let (down, up, tab, escape) = (
        key(Key::DownArrow),
        key(Key::UpArrow),
        key(Key::Tab),
        key(Key::Escape),
    );
    let mut view = window.get_right_pane();
    view.path_text = "/srv".into();
    window.set_right_pane(view);
    window.invoke_edit_path(1);
    // The field that shows: the other pane's is hidden.
    let field = || labelled(&window, "경로", AccessibleRole::TextInput).remove(0);

    // The text goes to Rust as it changes (→ ends the selection at the end of the text).
    chord(&window, &[&key(Key::RightArrow)]);
    chord(&window, &["/"]);
    chord(&window, &["d"]);
    assert_eq!(taken(), ["edited 1 /srv/", "edited 1 /srv/d"]);
    // Without a list, the arrows are the field's own.
    chord(&window, &[&down]);
    assert_eq!(taken(), Vec::<String>::new());

    // With the list Rust gives: its rows show under the field, ↑↓ step through them, Tab
    // completes the text, Esc closes the list and keeps the field.
    let mut view = window.get_right_pane();
    view.completion = folder_menu(&["docs", "downloads"], -1, "");
    window.set_right_pane(view);
    assert_eq!(
        labelled(&window, "downloads", AccessibleRole::ListItem).len(),
        1
    );
    // It is as wide as the field and 6px more on either side, as far as the pane's frame, and
    // right under the field (the field takes the path row less 8px on either side, and 4px
    // above and below).
    let list = labelled(&window, "경로 자동 완성", AccessibleRole::Groupbox).remove(0);
    let row = path_row_of(&window, "오른쪽 패널");
    let (list_at, row_at) = (list.absolute_position(), row.absolute_position());
    assert!(
        (list_at.x - (row_at.x + 2.0)).abs() < 0.5,
        "{list_at:?} {row_at:?}"
    );
    assert!((list.size().width - (row.size().width - 4.0)).abs() < 0.5);
    let under = row_at.y + row.size().height - 4.0 + 2.0;
    assert!((list_at.y - under).abs() < 0.5, "{list_at:?} {row_at:?}");
    chord(&window, &[&down]);
    chord(&window, &[&up]);
    chord(&window, &[&tab]);
    assert_eq!(taken(), ["step 1 1", "step 1 -1", "complete 1 /srv/d"]);
    assert_eq!(field().accessible_value().as_deref(), Some("/srv/docs/"));
    chord(&window, &[&escape]);
    assert_eq!(taken(), ["dismissed 1"]);
    chord(&window, &["x"]);
    assert_eq!(taken(), ["edited 1 /srv/docs/x"]);
    // A click on a row chooses it, and the field closes.
    labelled(&window, "downloads", AccessibleRole::ListItem)
        .remove(0)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(taken(), ["chosen 1 1"]);
    chord(&window, &["y"]);
    assert_eq!(taken(), ["key y"]);

    // Rust closed the list: Esc closes the field, which drops the list too.
    let mut view = window.get_right_pane();
    view.completion = FolderMenuView::default();
    window.set_right_pane(view);
    window.invoke_edit_path(1);
    chord(&window, &[&escape]);
    chord(&window, &["z"]);
    assert_eq!(taken(), ["dismissed 1", "key z"]);
}

/// The path row of the pane named `pane` ("왼쪽 패널" or "오른쪽 패널").
fn path_row_of(window: &MainWindow, pane: &str) -> ElementHandle {
    labelled(window, pane, AccessibleRole::Groupbox)
        .remove(0)
        .query_descendants()
        .match_accessible_role(AccessibleRole::Groupbox)
        .match_predicate(|group| group.accessible_label().as_deref() == Some("경로"))
        .find_first()
        .expect("the path row")
}

#[test]
fn a_tab_before_the_first_completions_keeps_the_field_and_waits() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&calls);
    window.on_path_completed(move |side, text| {
        record.borrow_mut().push(format!("complete {side} {text}"));
        SharedString::new()
    });
    let record = Rc::clone(&calls);
    window.on_completion_step(move |side, delta| {
        record.borrow_mut().push(format!("step {side} {delta}"));
    });
    let record = Rc::clone(&calls);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(format!("key {text}"));
        true
    });
    let record = Rc::clone(&calls);
    window.on_path_edited(move |side, text| {
        record.borrow_mut().push(format!("edited {side} {text}"));
    });
    let taken = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    let key = |k: Key| char::from(k).to_string();
    let mut view = window.get_left_pane();
    view.path_text = "/srv/d".into();
    view.completion = FolderMenuView {
        pending: true,
        ..FolderMenuView::default()
    };
    window.set_left_pane(view);
    window.invoke_edit_path(0);
    chord(&window, &[&key(Key::RightArrow)]);
    // Rust waits for the first names: Tab goes to it and stays in the field, ↓ is the field's.
    chord(&window, &[&key(Key::Tab)]);
    chord(&window, &[&key(Key::DownArrow)]);
    chord(&window, &["x"]);
    assert_eq!(taken(), ["complete 0 /srv/d", "edited 0 /srv/dx"]);
    // The names come, and the text the Tab waited for fills the field.
    window.invoke_fill_path(0, "/srv/docs/".into());
    let field = labelled(&window, "경로", AccessibleRole::TextInput).remove(0);
    assert_eq!(field.accessible_value().as_deref(), Some("/srv/docs/"));
    chord(&window, &["y"]);
    assert_eq!(taken(), ["edited 0 /srv/docs/y"]);
    // A closed field takes no text.
    let mut view = window.get_left_pane();
    view.completion = FolderMenuView::default();
    window.set_left_pane(view);
    chord(&window, &[&key(Key::Escape)]);
    window.invoke_fill_path(0, "/elsewhere".into());
    chord(&window, &["z"]);
    assert_eq!(taken(), ["key z"]);
}

#[test]
fn esc_while_a_syllable_is_composed_closes_and_carries_out_nothing() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&calls);
    window
        .on_completion_dismissed(move |side| record.borrow_mut().push(format!("dismissed {side}")));
    let record = Rc::clone(&calls);
    window.on_path_entered(move |_, text| record.borrow_mut().push(format!("entered {text}")));
    let record = Rc::clone(&calls);
    window.on_path_completed(move |_, text| {
        record.borrow_mut().push(format!("complete {text}"));
        SharedString::new()
    });
    let record = Rc::clone(&calls);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(format!("key {text}"));
        true
    });
    let taken = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    let escape = char::from(Key::Escape).to_string();
    let mut view = window.get_right_pane();
    view.path_text = "/srv/".into();
    view.completion = folder_menu(&["docs"], 0, "");
    window.set_right_pane(view);
    window.invoke_edit_path(1);
    // Esc while a syllable is composed closes the list, and the field stays.
    compose(&window, "ㄷ");
    chord(&window, &[&escape]);
    assert_eq!(taken(), ["dismissed 1"]);
    // Rust closed the list: Esc closes the field, and nothing is entered or completed.
    let mut view = window.get_right_pane();
    view.completion = FolderMenuView::default();
    window.set_right_pane(view);
    compose(&window, "ㄷ");
    chord(&window, &[&escape]);
    assert_eq!(taken(), ["dismissed 1"]);
    chord(&window, &["q"]);
    assert_eq!(taken(), ["key q"]);
}

#[test]
fn the_completion_list_fits_a_short_pane_and_shows_its_cursor() {
    let window = window();
    // One pane above the other, the lower one as short as a pane gets.
    window.set_stacked(true);
    window.set_split_share(0.9);
    let names: Vec<String> = (1..=20).map(|n| format!("폴더 {n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for (side, pane) in [(1, "오른쪽 패널"), (0, "왼쪽 패널")] {
        let set = |cursor: i32| {
            let mut view = if side == 1 {
                window.get_right_pane()
            } else {
                window.get_left_pane()
            };
            view.path_text = "/srv/".into();
            view.completion = folder_menu(&names, cursor, "");
            if side == 1 {
                window.set_right_pane(view);
            } else {
                window.set_left_pane(view);
            }
        };
        set(-1);
        window.invoke_edit_path(side);
        // In the lower pane the list shows (as the window draws it), then the keys go down it to
        // its last row; in the upper one it is made with its cursor on that row already.
        if side == 1 {
            assert_eq!(
                labelled(&window, "경로 자동 완성", AccessibleRole::Groupbox).len(),
                1,
                "{pane}"
            );
        }
        set(19);
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
        }
        let height = window
            .window()
            .size()
            .to_logical(window.window().scale_factor())
            .height;
        let row = path_row_of(&window, pane);
        let field_top = row.absolute_position().y + 4.0;
        let field_bottom = row.absolute_position().y + row.size().height - 4.0;
        let list = labelled(&window, "경로 자동 완성", AccessibleRole::Groupbox).remove(0);
        let (top, bottom) = (
            list.absolute_position().y,
            list.absolute_position().y + list.size().height,
        );
        // In the window, and clear of the field.
        assert!(
            top >= 0.0 && bottom <= height,
            "{pane}: {top} {bottom} {height}"
        );
        assert!(
            top >= field_bottom || bottom <= field_top,
            "{pane}: {top} {bottom}"
        );
        // The cursor's row shows whole inside it.
        let last = labelled(&window, "폴더 20", AccessibleRole::ListItem);
        let last = last
            .iter()
            .find(|row| row.accessible_item_selected() == Some(true))
            .unwrap_or_else(|| panic!("{pane}: the cursor's row is made"));
        let (at, size) = (last.absolute_position(), last.size());
        assert!(
            at.y >= top && at.y + size.height <= bottom,
            "{pane}: row {} to {} in {top} to {bottom}",
            at.y,
            at.y + size.height
        );
        // The field closes for the other pane's turn.
        chord(&window, &[&char::from(Key::Escape).to_string()]);
        let mut view = if side == 1 {
            window.get_right_pane()
        } else {
            window.get_left_pane()
        };
        view.completion = FolderMenuView::default();
        if side == 1 {
            window.set_right_pane(view);
        } else {
            window.set_left_pane(view);
        }
        chord(&window, &[&char::from(Key::Escape).to_string()]);
    }
}

#[test]
fn the_subfolder_list_keeps_the_side_its_click_chose() {
    let window = window();
    // One pane above the other, the lower one as short as a pane gets.
    window.set_stacked(true);
    window.set_split_share(0.9);
    let pane = listed_pane(vec![]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, false));
    window.set_right_pane(models.view(&pane, true));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::ZERO);
    let chevron_of = |pane: &str| {
        path_row_of(&window, pane)
            .query_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .into_iter()
            .rfind(|button| {
                button
                    .accessible_label()
                    .is_some_and(|label| label.ends_with(SUBFOLDERS))
            })
            .expect("the last piece's chevron")
    };
    let loading = FolderMenuView {
        pending: true,
        ..folder_menu(&[], -1, "불러오는 중…")
    };
    let names = |count: usize| {
        let names: Vec<String> = (1..=count).map(|n| format!("여행 {n}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        folder_menu(&names, -1, "")
    };
    let place = |view: FolderMenuView| {
        window.set_subfolders(view);
        let list = labelled(&window, "하위 폴더", AccessibleRole::Groupbox).remove(0);
        (
            list.absolute_position().y,
            list.absolute_position().y + list.size().height,
        )
    };
    for (pane, up) in [("오른쪽 패널", true), ("왼쪽 패널", false)] {
        let chevron = chevron_of(pane);
        chevron.mock_single_click(slint::platform::PointerEventButton::Left);
        let (top, bottom) = (
            chevron.absolute_position().y,
            chevron.absolute_position().y + chevron.size().height,
        );
        // Under the short lower pane's `›` a full list does not fit, and above it it does: the
        // list goes above from the click on, while its folder is listed, and stays there
        // whatever comes, three names that would fit under it or eight. Under the upper
        // pane's, it goes under.
        for view in [loading.clone(), names(3), names(8)] {
            let rows = view.rows.row_count();
            let (list_top, list_bottom) = place(view);
            if up {
                assert!(list_bottom <= top, "{pane} {rows}: {list_bottom} {top}");
            } else {
                assert!(list_top >= bottom, "{pane} {rows}: {list_top} {bottom}");
            }
        }
        assert_eq!(window.get_subfolders_page(), 8, "{pane}");
        window.set_subfolders(FolderMenuView::default());
    }
}

#[test]
fn no_completion_key_acts_while_a_syllable_is_composed() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&calls);
    window.on_completion_step(move |_, delta| record.borrow_mut().push(format!("step {delta}")));
    let record = Rc::clone(&calls);
    window.on_path_completed(move |_, text| {
        record.borrow_mut().push(format!("complete {text}"));
        SharedString::new()
    });
    let record = Rc::clone(&calls);
    window.on_path_entered(move |_, text| record.borrow_mut().push(format!("entered {text}")));
    let key = |k: Key| char::from(k).to_string();
    let mut view = window.get_left_pane();
    view.path_text = "/srv/".into();
    view.completion = folder_menu(&["docs"], 0, "");
    window.set_left_pane(view);
    window.invoke_edit_path(0);
    chord(&window, &[&key(Key::RightArrow)]);
    // A syllable is being composed: Tab, the arrows and Enter leave it to the input method (the
    // arrows move the field's own cursor, ↑ to the start and ↓ back to the end).
    compose(&window, "ㄷ");
    for k in [Key::Tab, Key::UpArrow, Key::DownArrow, Key::Return] {
        chord(&window, &[&key(k)]);
    }
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());
    // Once it is committed, they act again.
    commit_composition(&window, "다");
    chord(&window, &[&key(Key::DownArrow)]);
    chord(&window, &[&key(Key::Tab)]);
    chord(&window, &[&key(Key::Return)]);
    assert_eq!(
        calls.borrow().as_slice(),
        ["step 1", "complete /srv/다", "entered /srv/다"]
    );
}

#[test]
fn a_long_path_starts_with_the_ellipsis_and_its_folders_follow() {
    let window = window();
    // Names that together are too wide for a pane in any font, each narrow enough to show
    // beside the last one (a CI runner may have no font for Hangul, which would draw Korean
    // names narrow or not at all).
    let mut path = std::env::temp_dir();
    for name in [
        "project papers of the team",
        "first half of the year 2026",
        "drafts of the yearly report",
        "notes sorted by department",
        "copies for the final review",
        "the folder before the last",
        "last",
    ] {
        path.push(name);
    }
    let folder = VPath::local(&path).expect("a local path");
    let crumbs = ui_bridge::crumbs(&rf_ui::pane::ancestors(&folder));
    let (pane, _) = Pane::new(folder, VisibilityFilter::default());
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    // As the event loop does before it draws: the pieces are made (a look at the window makes
    // them here), then their change handlers run.
    assert!(!labelled(&window, "last", AccessibleRole::Button).is_empty());
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
    }
    let row = labelled(&window, "경로", AccessibleRole::Groupbox)
        .into_iter()
        .min_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("the left pane's path row");
    let (row_x, row_width) = (row.absolute_position().x, row.size().width);
    // The pieces, without the `›` between them (each a button that lists a folder's folders).
    let mut pieces: Vec<ElementHandle> = row
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .into_iter()
        .filter(|piece| {
            !piece
                .accessible_label()
                .is_some_and(|label| label.ends_with(SUBFOLDERS))
        })
        .collect();
    pieces.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
    let place = |piece: &ElementHandle| {
        let x = piece.absolute_position().x - row_x;
        (
            piece.accessible_label().unwrap_or_default().to_string(),
            x,
            x + piece.size().width,
        )
    };
    let shown: Vec<_> = pieces.iter().map(place).collect();
    let [ellipsis, first, .., last] = shown.as_slice() else {
        panic!("a cut path: {shown:?}");
    };
    // The path is cut: the root and the folders after it up to the "…" piece's (the nearest
    // folder out of view, which it is named for) are hidden, and the folders after it show.
    // A path that is not cut starts with the root's piece instead, named as the "…" would be
    // with the root alone out of view: here more than the root is.
    let at = |label: &str| crumbs.iter().position(|crumb| crumb.label == label);
    let hidden = at(&ellipsis.0).expect("the … piece is named for a folder of the path");
    assert!(hidden >= 1, "the path is cut after the root: {shown:?}");
    assert_eq!(at(&first.0), Some(hidden + 1), "{shown:?}");
    assert_eq!(shown.len(), crumbs.len() - hidden, "{shown:?}");
    // The "…" piece starts the row, and the first folder shown follows it after the `›`
    // (16px wide), with no gap.
    assert!(ellipsis.1 <= 8.0, "the … piece starts the row: {shown:?}");
    assert!(
        first.1 - ellipsis.2 <= 18.0,
        "the first folder shown follows the … piece: {shown:?}"
    );
    assert_eq!(last.0, "last");
    assert!(
        last.2 <= row_width,
        "the last folder shows whole: {shown:?}"
    );
}

#[test]
fn rows_that_come_and_go_reach_the_list() {
    let window = window();
    let rows = Rc::new(FileRows::default());
    let names = |list: &[&str]| {
        let files = list.iter().map(|name| entry(name, EntryKind::File, 1));
        rf_ui::pane::shared(files)
    };
    let none = Selection::default();
    rows.sync(&names(&["a.txt", "b.txt", "c.txt"]), &none);
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::clone(&rows)),
        ..PaneView::default()
    });
    // The rows the left list draws, in their order.
    let drawn = || -> Vec<String> {
        let mut items: Vec<(usize, String)> = window
            .root_element()
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .into_iter()
            .filter_map(|row| Some((row.accessible_item_index()?, row.accessible_label()?.into())))
            .collect();
        items.sort();
        items.into_iter().map(|(_, label)| label).collect()
    };
    assert_eq!(drawn(), ["a.txt", "b.txt", "c.txt"]);

    // Another app adds one file and removes another: the model reports the two rows, and the
    // list draws the new set without a new view.
    rows.sync(&names(&["a.txt", "ab.txt", "c.txt"]), &none);
    assert_eq!(drawn(), ["a.txt", "ab.txt", "c.txt"]);
}

#[test]
fn sort_header_invokes_callback() {
    let window = window();
    let sorted = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&sorted);
    window.on_sort(move |side, column, then| record.borrow_mut().push((side, column, then)));
    // The heads after the name come from the pane's view.
    let models = [PaneModels::default(), PaneModels::default()];
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    window.set_left_pane(models[0].view(&pane, true));
    window.set_right_pane(models[1].view(&pane, false));

    // Both panes have the heads; the left one comes first.
    let size_heads = labelled(&window, "크기", AccessibleRole::Button);
    assert_eq!(size_heads.len(), 2);
    size_heads[0].invoke_accessible_default_action();
    size_heads[1].invoke_accessible_default_action();
    labelled(&window, "이름", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(
        sorted.borrow().as_slice(),
        [(0, 1, false), (1, 1, false), (0, 0, false)]
    );
}

/// A window whose left pane lists two files in 자세히 with the default columns (크기, 수정한
/// 날짜, 종류), and what its header's callbacks and a drop check were called with.
fn header_window() -> (MainWindow, PaneModels, Rc<RefCell<Vec<String>>>) {
    let window = window();
    let pane = listed_pane(vec![
        entry("a.txt", EntryKind::File, 10),
        entry("bb.txt", EntryKind::File, 2000),
    ]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let calls = Rc::new(RefCell::new(Vec::new()));
    let note = |calls: &Rc<RefCell<Vec<String>>>| {
        let calls = Rc::clone(calls);
        move |call: String| calls.borrow_mut().push(call)
    };
    let record = note(&calls);
    window.on_column_toggled(move |side, column| record(format!("toggle {side} {column}")));
    let record = note(&calls);
    window.on_column_moved(move |side, from, slot| record(format!("move {side} {from} {slot}")));
    let record = note(&calls);
    window.on_column_resized(move |side, column, width| {
        record(format!("width {side} {column} {width}"));
    });
    let record = note(&calls);
    window.on_column_texts(move |side, column, first, count| {
        record(format!("texts {side} {column} {first} {count}"));
        "1023.9 KB\n2 KB".into()
    });
    let record = note(&calls);
    window.on_sort(move |side, column, then| record(format!("sort {side} {column} {then}")));
    let record = note(&calls);
    window.on_drop_check(move |_, _, _, _| {
        record("drop-check".to_owned());
        DragAction::None
    });
    (window, models, calls)
}

/// The box of the column head called `title` of the left pane (the right pane, empty, has the
/// name's head too).
fn head_box(window: &MainWindow, title: &str) -> (LogicalPosition, LogicalSize) {
    let found = labelled(window, title, AccessibleRole::Button);
    assert!(!found.is_empty(), "a head {title}");
    (found[0].absolute_position(), found[0].size())
}

#[test]
fn a_head_s_menu_shows_and_hides_the_columns() {
    use slint::platform::PointerEventButton;
    let (window, _models, calls) = header_window();
    for (head, item, call) in [
        ("크기", "만든 날짜", "toggle 0 4"),
        ("이름", "종류", "toggle 0 3"),
        ("종류", "속성", "toggle 0 6"),
        ("이름", "라벨", "toggle 0 17"),
        ("크기", "태그", "toggle 0 18"),
    ] {
        labelled(&window, head, AccessibleRole::Button)[0]
            .mock_single_click(PointerEventButton::Right);
        choose_item(&window, item);
        assert_eq!(calls.borrow_mut().drain(..).collect::<Vec<_>>(), [call]);
    }
}

#[test]
fn a_head_dragged_along_the_header_moves_its_column_and_drags_no_items() {
    let (window, _models, calls) = header_window();
    let (size_at, _) = head_box(&window, "크기");
    let (kind_at, kind_size) = head_box(&window, "종류");
    let kind = LogicalPosition::new(
        kind_at.x + kind_size.width / 2.0,
        kind_at.y + kind_size.height / 2.0,
    );
    // Let go before the size's middle: the kind goes first.
    let before_size = LogicalPosition::new(size_at.x + 4.0, kind.y);
    drag_to(&window, kind, before_size);
    pointer(&window, "release", before_size);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["move 0 2 0"],
        "no click of the head, and no drop asked about"
    );
    // A short move is a click: it sorts.
    pointer(&window, "press", kind);
    pointer(&window, "move", LogicalPosition::new(kind.x + 3.0, kind.y));
    pointer(
        &window,
        "release",
        LogicalPosition::new(kind.x + 3.0, kind.y),
    );
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["sort 0 3 false"]
    );
}

#[test]
fn a_border_dragged_resizes_its_own_column_and_a_double_click_fits_it() {
    let (window, _models, calls) = header_window();
    let head = |title: &str| head_box(&window, title);
    let ((modified_at, modified_size), size, (kind_at, _)) =
        (head("수정한 날짜"), head("크기"), head("종류"));
    // The border before 수정한 날짜, in the gap between it and 크기.
    let border = LogicalPosition::new(
        modified_at.x - 5.0,
        modified_at.y + modified_size.height / 2.0,
    );
    let at = |dx: f32| LogicalPosition::new(border.x + dx, border.y);
    pointer(&window, "move", border);
    pointer(&window, "press", border);
    for step in [5.0, 10.0, 20.0] {
        pointer(&window, "move", at(step));
    }
    // While it is dragged: the column is narrower, the columns after it stay where they are, and
    // those before it go along with the border, the name taking the room.
    let (now_at, now_size) = head("수정한 날짜");
    assert_eq!(
        (now_at.x, now_size.width),
        (modified_at.x + 20.0, modified_size.width - 20.0)
    );
    assert_eq!(head("종류").0.x, kind_at.x);
    assert_eq!(head("크기").0.x, size.0.x + 20.0);
    assert_eq!(head("크기").1, size.1);
    pointer(&window, "release", at(20.0));
    // That column alone takes a new width.
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["width 0 2 106"]
    );

    // To the left, past the room of the name: the name keeps its least room and the list
    // scrolls, so that the columns after the border stay where they are; the column goes as
    // wide as a column can.
    let (name_at, _) = head("이름");
    pointer(&window, "press", border);
    for step in [-100.0, -300.0, -600.0] {
        pointer(&window, "move", at(step));
    }
    assert_eq!(head("수정한 날짜").1.width, 600.0);
    assert_eq!(head("종류").0.x, kind_at.x);
    assert_eq!(
        labelled(&window, "이름", AccessibleRole::Button).len(),
        1,
        "the left pane's name scrolled out of view (the right pane's shows)"
    );
    pointer(&window, "release", at(-600.0));
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["width 0 2 600"]
    );
    // Rust kept the old width here: the list scrolls back, the heads as they were.
    assert_eq!(head("이름").0.x, name_at.x);

    // A double click fits the column to the texts of the rows on screen.
    for _ in 0..2 {
        pointer(&window, "press", border);
        pointer(&window, "release", border);
    }
    let noted = calls.borrow_mut().drain(..).collect::<Vec<_>>();
    assert_eq!(noted.len(), 2, "{noted:?}");
    assert!(noted[0].starts_with("texts 0 2 0 "), "{noted:?}");
    assert!(noted[1].starts_with("width 0 2 "), "{noted:?}");
}

#[test]
fn a_head_held_at_an_end_of_a_wide_header_scrolls_it_that_way() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let mut pane = listed_pane(vec![entry("a.txt", EntryKind::File, 10)]);
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL.into_iter().map(ShownColumn::new).collect(),
        ..FolderView::default()
    });
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let moves = Calls::default();
    let record = moves.clone();
    window
        .on_column_moved(move |side, from, slot| record.note(format!("move {side} {from} {slot}")));
    let tick = || {
        for _ in 0..200 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(40));
            slint::platform::update_timers_and_animations();
        }
    };
    // The heads are wider than the list: PDF 쪽수, the last, is out of view on the right.
    let list = labelled(&window, "항목 목록", AccessibleRole::List).remove(0);
    let (list_at, list_size) = (list.absolute_position(), list.size());
    let last = || labelled(&window, "PDF 쪽수", AccessibleRole::Button).len();
    assert_eq!(last(), 0);
    let (size_at, size_size) = head_box(&window, "크기");
    let from = LogicalPosition::new(
        size_at.x + size_size.width / 2.0,
        size_at.y + size_size.height / 2.0,
    );
    // 크기 dragged to just inside the list's right end, and held there.
    let right_end = LogicalPosition::new(list_at.x + list_size.width - 6.0, from.y);
    assert!(!scroll_cue_shows(&window));
    drag_to(&window, from, right_end);
    assert!(scroll_cue_shows(&window));
    tick();
    // The header scrolled under the still pointer as far as its end: the last head came into
    // view, and the one that is held goes after it.
    assert_eq!(last(), 1);
    pointer(&window, "release", right_end);
    assert_eq!(
        moves.take(),
        [format!("move 0 0 {}", Column::OPTIONAL.len())]
    );
    assert!(!scroll_cue_shows(&window));
}

#[test]
fn every_column_chosen_shows_and_the_list_scrolls_sideways_when_they_overflow() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let mut pane = listed_pane(vec![
        entry("a.txt", EntryKind::File, 10),
        entry("bb.txt", EntryKind::File, 2000),
    ]);
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL.into_iter().map(ShownColumn::new).collect(),
        ..FolderView::default()
    });
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let head = |title: &str| head_box(&window, title);

    // The heads are wider than the pane's list: the name keeps its least room, and the last
    // heads are right of the list, out of view.
    let list = labelled(&window, "항목 목록", AccessibleRole::List).remove(0);
    let (list_at, list_size) = (list.absolute_position(), list.size());
    let right = list_at.x + list_size.width;
    let (name_at, name_size) = head("이름");
    assert!(name_size.width >= 120.0 - 26.0, "{name_size:?}");
    let shown = || -> Vec<(Column, LogicalPosition, LogicalSize)> {
        Column::OPTIONAL
            .into_iter()
            .filter_map(|column| {
                let found = labelled(&window, column.title(), AccessibleRole::Button);
                found
                    .first()
                    .map(|head| (column, head.absolute_position(), head.size()))
            })
            .collect()
    };
    assert!(
        !shown()
            .iter()
            .any(|(column, ..)| *column == Column::Attributes),
        "속성 is out of view"
    );

    // A sideways scroll moves the heads and the rows together.
    let name_text = || labelled(&window, "a.txt", AccessibleRole::Text)[0].absolute_position();
    let text_at = name_text();
    let scroll = |dx: f32| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(list_at.x + 60.0, list_at.y + 40.0),
                delta_x: dx,
                delta_y: 0.0,
            });
        // A wheel scrolls smoothly, for a short while.
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(500));
    };
    // (Not so far that the name goes out of view: the right pane's would be the one found.)
    scroll(-40.0);
    let moved = name_at.x - head("이름").0.x;
    assert_eq!(moved, 40.0, "the heads scrolled");
    assert_eq!(text_at.x - name_text().x, moved, "the rows with them");
    // Every column chosen comes into view, as wide as it is, and the list scrolls as far as
    // the last one, whole, and no further.
    let mut seen = Vec::new();
    for _ in 0..20 {
        for (column, _, size) in shown() {
            assert_eq!(
                f64::from(size.width),
                f64::from(column.default_width()),
                "{column:?}"
            );
            if !seen.contains(&column) {
                seen.push(column);
            }
        }
        scroll(-100.0);
    }
    assert_eq!(seen.len(), Column::OPTIONAL.len(), "{seen:?}");
    // All of them fit to their texts at once.
    let fitted = Calls::default();
    let record = fitted.clone();
    window.on_column_resized(move |side, column, _| record.note(format!("{side} {column}")));
    window.invoke_fit_columns(0);
    let all = Column::OPTIONAL.map(|column| format!("0 {}", column.number()));
    assert_eq!(fitted.take(), all);
    let (_, last_at, last_size) = shown().pop().expect("a head in view");
    let end = last_at.x + last_size.width;
    assert!(end <= right && end > right - 20.0, "{end} {right}");
}

/// A song's length, artist and album, a photo's size and date and a document's pages show in their
/// columns once they are known, and are there for a screen reader; the row of a file that says
/// nothing, or has not been read, stays empty. An order waits for the files it needs.
#[test]
fn the_columns_of_a_song_show_and_a_reader_hears_them() {
    let window = window();
    window.window().set_size(LogicalSize::new(1900.0, 560.0));
    window.set_dual_pane(false);
    let entries =
        ["곡.mp3", "b.jpg", "c.pdf", "d.txt"].map(|name| entry(name, EntryKind::File, 10));
    let mut pane = listed_pane(entries.to_vec());
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL
            .into_iter()
            .filter(|column| column.needs_facts())
            .map(ShownColumn::new)
            .collect(),
        ..FolderView::default()
    });
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let shows = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    assert!(shows("곡.mp3") && !shows("3:05"));

    let tab = pane.active_tab_mut();
    let told = |at: usize, facts: Facts| Told {
        name: entries[at].name.clone(),
        stamp: Stamp::of(&entries[at]),
        facts: Arc::new(facts),
    };
    let song = Facts {
        length: Some(std::time::Duration::from_secs(185)),
        artist: Some("가수 이름".into()),
        album: Some("앨범 이름".into()),
        ..Facts::default()
    };
    let photo = Facts {
        size: Some((4032, 3024)),
        taken: Some(Moment {
            year: 2024,
            month: 5,
            day: 9,
            hour: 7,
            minute: 3,
            second: 59,
        }),
        ..Facts::default()
    };
    let generation = tab.generation();
    assert!(tab.learn(generation, vec![told(0, song), told(1, photo)]));
    window.set_left_pane(models.view(&pane, true));
    slint::platform::update_timers_and_animations();
    for text in [
        "3:05",
        "가수 이름",
        "앨범 이름",
        "4032 × 3024",
        "2024-05-09 07:03",
    ] {
        assert!(shows(text), "{text}");
    }

    // Sorted by the pages, the document is waited for, and the rows stay.
    let tab = pane.active_tab_mut();
    tab.set_sort(rf_vfs::SortKey::Pages);
    assert_eq!(tab.take_sort_request(), None);
    assert_eq!(tab.reading(), Some((0, 1)));
    let pages = Facts {
        pages: Some(1204),
        ..Facts::default()
    };
    assert!(tab.learn(generation, vec![told(2, pages)]));
    assert_eq!(tab.take_sort_request(), None);
    window.set_left_pane(models.view(&pane, true));
    slint::platform::update_timers_and_animations();
    assert!(shows("1,204"));
    let top = |text: &str| {
        labelled(&window, text, AccessibleRole::Text)[0]
            .absolute_position()
            .y
    };
    assert!(top("c.pdf") < top("b.jpg") && top("b.jpg") < top("곡.mp3"));
}

/// The list tells which rows it shows: from the first to the last, in part too, as it scrolls, as
/// the window changes and when other rows come.
#[test]
fn the_list_tells_which_rows_it_shows() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_visible_range(move |side, first, last| {
        record.note(format!("{side} {first} {last}"));
    });
    let settle = || {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(500));
        slint::platform::update_timers_and_animations();
    };
    settle();
    calls.take();
    let entries = (0..200).map(|i| entry(&format!("{i:03}.jpg"), EntryKind::File, 10));
    let mut pane = listed_pane(entries.collect());
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    settle();
    let list = labelled(&window, "항목 목록", AccessibleRole::List).remove(0);
    let last = |calls: &Calls| -> (i32, i32) {
        let told = calls.take().pop().expect("the list tells");
        let mut parts = told.split(' ').map(|part| part.parse().expect("a number"));
        assert_eq!(parts.next(), Some(0), "the left pane");
        (
            parts.next().expect("the first"),
            parts.next().expect("the last"),
        )
    };
    let (first, end) = last(&calls);
    assert_eq!(first, 0);
    assert!((10..40).contains(&end), "{end}");
    // Scrolled down by some rows.
    let at = list.absolute_position();
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(at.x + 60.0, at.y + 40.0),
            delta_x: 0.0,
            delta_y: -300.0,
        });
    settle();
    let (first, scrolled) = last(&calls);
    assert!(first > 3 && scrolled > end, "{first} {scrolled}");
    // A smaller window shows fewer.
    window.window().set_size(LogicalSize::new(900.0, 460.0));
    settle();
    let (_, smaller) = last(&calls);
    assert!(smaller < scrolled, "{smaller} {scrolled}");
    // Few rows: up to the last of them.
    pane.active_tab_mut()
        .set_name_filter("00", rf_search::PatternSyntax::Loose);
    window.set_left_pane(models.view(&pane, true));
    settle();
    let shown = i32::try_from(pane.active_tab().visible().len()).expect("a few");
    assert_eq!(last(&calls).1, shown - 1);
}

#[test]
fn the_columns_order_and_widths_come_from_the_menus_and_the_keys() {
    use slint::platform::PointerEventButton;
    let (window, _models, calls) = header_window();
    let taken = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    // The sub-menus open after the menu they are in: of two items of one title (a column's,
    // to show or hide it and to move it), the last is the sub-menu's (the heads are buttons;
    // the menu's items are the items of a list each, its panels the lists).
    let choose_last = |title: &str| {
        labelled(&window, title, AccessibleRole::ListItem)
            .pop()
            .unwrap_or_else(|| panic!("the menu shows {title}"))
            .mock_single_click(PointerEventButton::Left);
    };
    let open_head_menu = |path: &[&str]| {
        labelled(&window, "크기", AccessibleRole::Button)[0]
            .mock_single_click(PointerEventButton::Right);
        for item in path {
            choose_last(item);
        }
    };
    // The head's menu: 열 순서 ▸ a column ▸ 왼쪽으로 or 오른쪽으로 (크기, 수정한 날짜, 종류).
    for (column, item, call) in [
        ("크기", "오른쪽으로", "move 0 0 2"),
        ("종류", "왼쪽으로", "move 0 2 1"),
        ("수정한 날짜", "왼쪽으로", "move 0 1 0"),
    ] {
        open_head_menu(&["열 순서", column]);
        choose_item(&window, item);
        assert_eq!(taken(), [call], "{column} {item}");
    }
    // The first column goes no further left, the last no further right.
    for (column, item) in [("크기", "왼쪽으로"), ("종류", "오른쪽으로")] {
        open_head_menu(&["열 순서", column]);
        choose_item(&window, item);
        assert_eq!(taken(), Vec::<String>::new(), "{column} {item}");
        for _ in 0..3 {
            press(&window, Key::Escape);
        }
    }
    // 모든 열 너비 맞추기 fits each column after the name.
    open_head_menu(&[]);
    choose_item(&window, "모든 열 너비 맞추기");
    let fitted = taken();
    assert_eq!(fitted.len(), 6, "{fitted:?}");
    for (pair, column) in fitted.chunks(2).zip([1, 2, 3]) {
        assert!(
            pair[0].starts_with(&format!("texts 0 {column} ")),
            "{fitted:?}"
        );
        assert!(
            pair[1].starts_with(&format!("width 0 {column} ")),
            "{fitted:?}"
        );
    }
    // The same from Rust (the key) for the pane it names.
    window.invoke_fit_columns(0);
    assert_eq!(taken().len(), 6);

    // The 보기 menu's 열 has them too, for the active pane.
    let record = Rc::clone(&calls);
    window.on_command(move |name| record.borrow_mut().push(format!("command {name}")));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    // (Its items are the items of a list each, the menu's panels its lists.)
    for item in ["열", "열 순서", "수정한 날짜", "오른쪽으로"] {
        labelled(&window, item, AccessibleRole::ListItem)
            .pop()
            .unwrap_or_else(|| panic!("the menu shows {item}"))
            .mock_single_click(PointerEventButton::Left);
    }
    assert_eq!(taken(), ["move 0 1 3"]);
    button.invoke_accessible_default_action();
    choose_item(&window, "열");
    // (The test window has no keys set: the item's title is the name alone.)
    choose_item(&window, "모든 열 너비 맞추기");
    assert_eq!(taken(), ["command fit-columns"]);
}

#[test]
fn the_arrows_scroll_details_sideways() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let mut pane = listed_pane(vec![entry("a.txt", EntryKind::File, 10)]);
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL.into_iter().map(ShownColumn::new).collect(),
        ..FolderView::default()
    });
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let size_x = || head_box(&window, "크기").0.x;
    let at = size_x();
    // A step to the right: the heads and the rows go left.
    window.invoke_scroll_sideways(0, true);
    assert_eq!(size_x(), at - 80.0);
    // Back, and no further than the start.
    window.invoke_scroll_sideways(0, false);
    window.invoke_scroll_sideways(0, false);
    assert_eq!(size_x(), at);
    // As far as the last column, whole.
    for _ in 0..40 {
        window.invoke_scroll_sideways(0, true);
    }
    let list = labelled(&window, "항목 목록", AccessibleRole::List).remove(0);
    let right = list.absolute_position().x + list.size().width;
    let (last_at, last_size) = head_box(&window, "PDF 쪽수");
    assert_eq!(last_at.x + last_size.width + 12.0, right);

    // The bar under the rows: a press at its left end scrolls back to the start, a drag of its
    // thumb to the right as far as the end.
    let bar_y = list.absolute_position().y + list.size().height + 5.0;
    let left = list.absolute_position().x;
    pointer(&window, "press", LogicalPosition::new(left + 2.0, bar_y));
    pointer(&window, "release", LogicalPosition::new(left + 2.0, bar_y));
    assert_eq!(size_x(), at);
    pointer(&window, "press", LogicalPosition::new(left + 10.0, bar_y));
    pointer(&window, "move", LogicalPosition::new(left + 60.0, bar_y));
    pointer(&window, "move", LogicalPosition::new(right, bar_y));
    pointer(&window, "release", LogicalPosition::new(right, bar_y));
    let (last_at, last_size) = head_box(&window, "PDF 쪽수");
    assert_eq!(last_at.x + last_size.width + 12.0, right);
}

#[test]
fn a_right_click_beside_the_heads_opens_their_menu_with_its_marks() {
    use slint::platform::PointerEventButton;
    let (window, _models, _calls) = header_window();
    // Left of the name's head, in the header's padding.
    let (name_at, name_size) = head_box(&window, "이름");
    let beside = LogicalPosition::new(name_at.x - 6.0, name_at.y + name_size.height / 2.0);
    window.window().dispatch_event(WindowEvent::PointerPressed {
        position: beside,
        button: PointerEventButton::Right,
    });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: beside,
            button: PointerEventButton::Right,
        });
    // The heads' menu, with the marks of the columns that show: 크기, 수정한 날짜, 종류.
    assert_eq!(shown_menu(&window).as_deref(), Some("열 머리 메뉴"));
    assert_eq!(menu_marks(&window), 3);
    for column in ["크기", "수정한 날짜", "종류"] {
        assert!(menu_marked(&window, column), "{column}");
    }
}

#[test]
fn the_tree_shows_places_and_folders() {
    const GB: u64 = 1 << 30;
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_tree_clicked(move |_, i| record.borrow_mut().push(("clicked", i)));
    let record = Rc::clone(&calls);
    window.on_tree_toggled(move |_, i| record.borrow_mut().push(("toggled", i)));

    let home = VPath::local(std::env::temp_dir().join("home")).expect("a local path");
    let (disk, disk_label) = system_drive();
    let places = [
        Place {
            label: "홈".to_owned(),
            path: home.clone(),
            kind: PlaceKind::Favorite(KnownFolder::Home),
            space: None,
            ejects: None,
        },
        Place {
            label: disk_label.clone(),
            path: disk,
            kind: PlaceKind::Drive,
            space: Some(DiskSpace {
                total: 512 * GB,
                free: 130 * GB,
                available: 128 * GB,
            }),
            ejects: None,
        },
    ];
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots(
        places
            .iter()
            .map(|place| (place.label.clone(), place.path.clone())),
    );
    let rows = Rc::new(TreeRows::default());
    rows.sync(&tree, &places);
    window.set_tree(ModelRc::from(Rc::clone(&rows)));

    assert_eq!(labelled(&window, "즐겨찾기", AccessibleRole::Text).len(), 1);
    assert_eq!(labelled(&window, "드라이브", AccessibleRole::Text).len(), 1);
    let drive = labelled(&window, &disk_label, AccessibleRole::ListItem);
    assert_eq!(
        drive[0].accessible_description().as_deref(),
        Some("128 GB 남음 / 512 GB")
    );
    assert_eq!(drive[0].accessible_expandable(), Some(true));
    assert_eq!(drive[0].accessible_expanded(), Some(false));
    // A click shows the row's folder; the chevron (the expand action) opens the row.
    drive[0].invoke_accessible_default_action();
    labelled(&window, "홈", AccessibleRole::ListItem)[0].invoke_accessible_expand_action();
    assert_eq!(calls.borrow().as_slice(), [("clicked", 1), ("toggled", 0)]);

    // Home opens and its folders come into the list, the pane's folder selected, without a
    // new model.
    let request = tree.toggle(0).expect("home is listed");
    tree.apply_children(
        request.generation,
        vec![
            Entry::new("a", EntryKind::Dir),
            Entry::new("b", EntryKind::Dir),
        ],
    );
    tree.reveal(&home.join("b").expect("a plain name"));
    rows.sync(&tree, &places);
    let mut drawn: Vec<(usize, String, bool)> = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .filter_map(|row| {
            Some((
                row.accessible_item_index()?,
                row.accessible_label()?.into(),
                row.accessible_item_selected()?,
            ))
        })
        .collect();
    drawn.sort();
    assert_eq!(
        drawn,
        [
            (0, "홈".to_owned(), false),
            (1, "a".to_owned(), false),
            (2, "b".to_owned(), true),
            (3, disk_label, false),
        ]
    );
    let home_row = labelled(&window, "홈", AccessibleRole::ListItem);
    assert_eq!(home_row[0].accessible_expanded(), Some(true));
}

#[test]
fn the_job_panel_shows_its_rows_and_buttons() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    for (name, record) in [("pause", Rc::clone(&calls)), ("cancel", Rc::clone(&calls))] {
        let record = Rc::clone(&record);
        if name == "pause" {
            window.on_job_pause(move |i| record.borrow_mut().push(("pause", i)));
        } else {
            window.on_job_cancel(move |i| record.borrow_mut().push(("cancel", i)));
        }
    }
    assert!(labelled(&window, "일시정지", AccessibleRole::Button).is_empty());
    let rows = Rc::new(slint::VecModel::from(vec![JobRowView {
        title: "복사 중".into(),
        detail: "assets → /home/me/백업".into(),
        progress: 0.25,
        progress_text: "3 / 12 항목 · 48 MB/s · 남은 시간 약 20초 · 대기 중인 작업 1개".into(),
        ..JobRowView::default()
    }]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    assert_eq!(labelled(&window, "복사 중", AccessibleRole::Text).len(), 1);
    assert_eq!(
        labelled(
            &window,
            "3 / 12 항목 · 48 MB/s · 남은 시간 약 20초 · 대기 중인 작업 1개",
            AccessibleRole::Text
        )
        .len(),
        1
    );
    labelled(&window, "일시정지", AccessibleRole::Button)[0].invoke_accessible_default_action();
    labelled(&window, "취소", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.borrow().as_slice(), [("pause", 0), ("cancel", 0)]);
    // A paused job offers to go on.
    rows.set_row_data(
        0,
        JobRowView {
            paused: true,
            title: "일시정지됨".into(),
            ..rows.row_data(0).expect("a row")
        },
    );
    assert_eq!(labelled(&window, "계속", AccessibleRole::Button).len(), 1);
}

/// A line of 최근 완료.
fn recent_row(title: &str, details: bool) -> RecentRowView {
    RecentRowView {
        title: title.into(),
        detail: "assets → 백업".into(),
        stats: "복사 12개 · 건너뜀 0개 · 오류 0개 · 평균 48 MB/s · 걸린 시간 1분 20초".into(),
        details,
        ok: !details,
    }
}

#[test]
fn the_recent_list_shows_its_head_and_opens_to_its_lines() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_recent_toggled(move || record.note("toggled"));
    let record = calls.clone();
    window.on_recent_cleared(move || record.note("cleared"));
    let record = calls.clone();
    window.on_recent_details(move |i| record.note(format!("details {i}")));
    let record = calls.clone();
    window.on_recent_save(move |i| record.note(format!("save {i}")));
    assert!(labelled(&window, "펼치기", AccessibleRole::Button).is_empty());

    // With no job running, the panel shows for the jobs that ended: their head alone.
    let rows = Rc::new(slint::VecModel::from(vec![
        recent_row("복사했지만 일부 항목을 처리하지 못했습니다", true),
        recent_row("복사했습니다", false),
    ]));
    window.set_recent_rows(ModelRc::from(Rc::clone(&rows)));
    // Its head, as Rust words it with the count.
    window.set_recent_title(rf_ui::words::recent_head(2).into());
    assert_eq!(
        labelled(&window, "최근 완료 2개", AccessibleRole::Text).len(),
        1
    );
    assert!(labelled(&window, "복사했습니다", AccessibleRole::Text).is_empty());
    labelled(&window, "펼치기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    labelled(&window, "지우기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["toggled", "cleared"]);

    // Open: each line, 자세히 only where there are items to tell of, 로그 저장… on each.
    window.set_recent_open(true);
    assert_eq!(labelled(&window, "접기", AccessibleRole::Button).len(), 1);
    assert_eq!(
        labelled(&window, "복사했습니다", AccessibleRole::Text).len(),
        1
    );
    assert_eq!(
        labelled(
            &window,
            "복사 12개 · 건너뜀 0개 · 오류 0개 · 평균 48 MB/s · 걸린 시간 1분 20초",
            AccessibleRole::Text
        )
        .len(),
        2
    );
    let details = labelled(&window, "자세히", AccessibleRole::Button);
    assert_eq!(details.len(), 1);
    details[0].invoke_accessible_default_action();
    let saves = labelled(&window, "로그 저장…", AccessibleRole::Button);
    assert_eq!(saves.len(), 2);
    saves[1].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["details 0", "save 1"]);
}

#[test]
fn a_toast_stays_while_the_pointer_is_over_it() {
    let window = window();
    let shown = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    let pointer = |position: LogicalPosition| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        // Runs the toast's `changed` handlers.
        slint::platform::update_timers_and_animations();
    };
    window.invoke_show_toast("항목 1개를 복사했습니다".into(), "되돌리기".into(), 3);
    slint::platform::update_timers_and_animations();
    let toast = labelled(&window, "항목 1개를 복사했습니다", AccessibleRole::Text)
        .into_iter()
        .next()
        .expect("the toast shows");
    let (at, size) = (toast.absolute_position(), toast.size());
    let over = LogicalPosition::new(at.x + 8.0, at.y + size.height / 2.0);

    // Over it, its time does not run out.
    pointer(over);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(20));
    assert!(shown("항목 1개를 복사했습니다"));
    // Once the pointer leaves, it has its 8 seconds again in full.
    pointer(LogicalPosition::new(10.0, 10.0));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(7));
    assert!(shown("항목 1개를 복사했습니다"));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1500));
    assert!(!shown("항목 1개를 복사했습니다"));
}

#[test]
fn a_busy_notice_stays_until_its_work_is_done() {
    let window = window();
    let shown = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    let pointer = |position: LogicalPosition| {
        window
            .window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        slint::platform::update_timers_and_animations();
    };
    window.invoke_show_busy("원본을 확인하는 중…".into(), 7);
    slint::platform::update_timers_and_animations();
    let note = labelled(&window, "원본을 확인하는 중…", AccessibleRole::Text)
        .into_iter()
        .next()
        .expect("the notice shows");
    let (at, size) = (note.absolute_position(), note.size());

    // However long the worker takes, and after the pointer has been over it.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(20));
    assert!(shown("원본을 확인하는 중…"));
    pointer(LogicalPosition::new(at.x + 8.0, at.y + size.height / 2.0));
    pointer(LogicalPosition::new(10.0, 10.0));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(20));
    assert!(shown("원본을 확인하는 중…"));
    // The end of another work leaves it; the end of its own takes it away.
    window.invoke_end_busy(6);
    assert!(shown("원본을 확인하는 중…"));
    window.invoke_end_busy(7);
    assert!(!shown("원본을 확인하는 중…"));

    // A toast that took its place stays when its work ends, and goes in its own time.
    window.invoke_show_busy("원본을 확인하는 중…".into(), 8);
    window.invoke_show_toast("항목 1개를 처리하지 못했습니다".into(), "자세히".into(), 9);
    window.invoke_end_busy(8);
    // Starts the toast's timer, as the event loop would.
    slint::platform::update_timers_and_animations();
    assert!(shown("항목 1개를 처리하지 못했습니다"));
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(9));
    assert!(!shown("항목 1개를 처리하지 못했습니다"));
}

/// The longest notices with a button fit the smallest window at the largest text, in both languages:
/// their text wraps, and the button and the one that closes keep the whole of their room. A short
/// notice is one line, as wide as it needs.
#[test]
fn a_long_notice_wraps_and_keeps_its_buttons_in_the_smallest_window() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    // Where the notice `text` is, and in it its button `action` and the one that closes it.
    let shown = |text: &str, action: &str, close: &str| {
        window.invoke_show_toast(text.into(), action.into(), 3);
        slint::platform::update_timers_and_animations();
        let toast = edges(&labelled(&window, text, AccessibleRole::Text)[0]);
        let buttons = [action, close].map(|name| {
            labelled(&window, name, AccessibleRole::Button)
                .iter()
                .map(edges)
                // The toolbar's 되돌리기 is far above.
                .find(|(top, ..)| *top >= toast.0)
                .expect("a button of the notice")
        });
        (toast, buttons)
    };
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        // With the words of Windows, whose name of the trash is the longer one in English.
        let args = [
            ("count", rf_ui::i18n::count(12)),
            (OS_ARG, os_arg(Os::Windows)),
        ];
        let say = |key: &str| words.text(key, &args);
        let (stay, close) = (say("trash-stay"), say("toast-close"));
        for (scale, key, action) in [100, 130].into_iter().flat_map(|scale| {
            [
                (scale, "trash-restored", "toast-undo"),
                (scale, "trash-folders-gone", "trash-restore-elsewhere"),
            ]
        }) {
            window.set_font_scale(scale);
            let action = say(action);
            let (_, whole) = shown("1", &action, &close);
            let (two, _) = shown("1\n1", &action, &close);
            let text = format!("{} · {stay}", say(key));
            let ((top, left, right, bottom), buttons) = shown(&text, &action, &close);
            let what = format!("{lang:?} {scale}%: {text}");
            assert!(left >= 23.5 && right <= 876.5, "{what}: {left}..{right}");
            // Two lines at most, both in the window.
            let high = bottom - top;
            assert!(top > 0.0 && bottom < 560.0, "{what}: {top}..{bottom}");
            assert!(high <= two.3 - two.0 + 0.5, "{what}: {high} of {two:?}");
            let mut from = left + 200.0;
            for (button, whole) in buttons.into_iter().zip(whole) {
                let (y, x, end, below) = button;
                assert!(x >= from && end <= right, "{what}: {x}..{end}");
                assert!(
                    ((end - x) - (whole.2 - whole.1)).abs() < 0.5,
                    "{what}: {x}..{end}"
                );
                assert!(
                    ((y + below) - (top + bottom)).abs() < 1.0,
                    "{what}: {y}..{below}"
                );
                from = end;
            }
        }
    }
}

/// The notes of the disks that must not be unplugged keep a place of their own: a notice shows above
/// them, and no notice, time or other note takes one away. They fit the smallest window with the largest
/// text, in both languages, however long the disk's name is.
#[test]
fn the_notes_of_the_disks_stay_below_every_notice() {
    const LONG: &str =
        "여행 사진과 영상을 모아 둔 아주 긴 이름의 외장 디스크, 작년 것까지 모두 모아 둔 디스크";
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let closed = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&closed);
    window.on_eject_note_closed(move |disk| record.borrow_mut().push(disk));
    let place = |text: &str| {
        let shown = labelled(&window, text, AccessibleRole::Text);
        shown.first().map(edges)
    };
    let say = |text: &str| {
        window.invoke_show_notice(text.into());
        slint::platform::update_timers_and_animations();
    };
    say("알림");
    let alone = place("알림").expect("the notice");
    window.invoke_drop_notice();

    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        let of = |key: &str, name: &str| words.text(key, &[("name", name.into())]);
        let notes = [
            (4, of("eject-going", LONG)),
            (9, of("eject-going", "USB")),
            (7, of("eject-unfinished", LONG)),
        ];
        window.set_eject_notes(ModelRc::from(notes.clone().map(|(id, text)| {
            rf_ui::EjectNote {
                id,
                text: text.into(),
            }
        })));
        for scale in [100, 130] {
            window.set_font_scale(scale);
            say("알림");
            let mut above = place("알림").expect("the notice");
            for (_, text) in &notes {
                let what = format!("{lang:?} {scale}%: {text}");
                let note = place(text).unwrap_or_else(|| panic!("{what}"));
                assert!(note.0 >= above.3, "{what}: {above:?} {note:?}");
                assert!(note.1 >= 23.5 && note.2 <= 876.5, "{what}: {note:?}");
                above = note;
            }
            assert!((above.2 - alone.2).abs() < 0.5, "{above:?} {alone:?}");
            assert!((above.3 - alone.3).abs() < 0.5, "{above:?} {alone:?}");
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(20));
            assert_eq!(place("알림"), None);
            assert!(notes.iter().all(|(_, text)| place(text).is_some()));
        }
        let close = labelled(&window, &of("toast-close", ""), AccessibleRole::Button);
        assert_eq!(close.len(), 3);
        for button in close {
            button.invoke_accessible_default_action();
        }
        assert_eq!(closed.take(), [4, 9, 7]);
        window.set_font_scale(100);
    }
}

#[test]
fn a_toast_button_answers_with_its_token() {
    let window = window();
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&clicked);
    window.on_notice_action(move |token| record.borrow_mut().push(("action", token)));
    let record = Rc::clone(&clicked);
    window.on_notice_closed(move |token| record.borrow_mut().push(("closed", token)));
    window.invoke_show_toast("항목 3개를 이동했습니다".into(), "되돌리기".into(), 7);
    assert!(!labelled(&window, "항목 3개를 이동했습니다", AccessibleRole::Text).is_empty());
    labelled(&window, "되돌리기", AccessibleRole::Button)
        .into_iter()
        .find(|button| button.accessible_enabled() != Some(false))
        .expect("the toast's button")
        .invoke_accessible_default_action();
    assert_eq!(clicked.borrow().as_slice(), [("action", 7)]);
    // A button that would no longer do what it says is hidden.
    window.invoke_show_toast("항목 1개를 이동했습니다".into(), "되돌리기".into(), 9);
    assert_eq!(
        labelled(&window, "되돌리기", AccessibleRole::Button).len(),
        2
    );
    window.set_notice_action_live(false);
    assert_eq!(
        labelled(&window, "되돌리기", AccessibleRole::Button).len(),
        1
    );
    window.set_notice_action_live(true);
    // A plain notice has no button; replacing a toast tells the old one is gone.
    window.invoke_show_toast("다른 알림".into(), "자세히".into(), 8);
    window.invoke_show_notice("알림".into());
    assert_eq!(
        clicked.borrow().as_slice(),
        [("action", 7), ("closed", 9), ("closed", 8)]
    );
    assert!(labelled(&window, "자세히", AccessibleRole::Button).is_empty());
}

#[test]
fn a_dialog_takes_the_keys_until_it_closes() {
    let window = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&answers);
    window.on_confirm_accepted(move || record.borrow_mut().push("accepted"));
    let record = Rc::clone(&answers);
    window.on_dialog_cancelled(move || record.borrow_mut().push("cancelled"));

    window.set_confirm_view(ConfirmView {
        title: "영구 삭제".into(),
        message: "휴지통을 쓸 수 없는 위치입니다.\n항목 1개를 영구 삭제할까요? 되돌릴 수 없습니다."
            .into(),
        detail: "‘a.txt’".into(),
        ok_text: "영구 삭제".into(),
        danger: true,
        ..ConfirmView::default()
    });
    window.set_dialog(DialogKind::Confirm);
    let message =
        "휴지통을 쓸 수 없는 위치입니다.\n항목 1개를 영구 삭제할까요? 되돌릴 수 없습니다.";
    assert_eq!(labelled(&window, message, AccessibleRole::Text).len(), 1);
    // The panes get no key while it shows, and Enter does not delete: it is on 취소.
    let down = char::from(Key::DownArrow).to_string();
    let enter = char::from(Key::Return).to_string();
    chord(&window, &[&down]);
    assert_eq!(keys.borrow().as_slice(), Vec::<String>::new());
    assert_eq!(answers.borrow().as_slice(), Vec::<&str>::new());
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), ["cancelled"]);
    // Esc is No.
    chord(&window, &[&char::from(Key::Escape).to_string()]);
    assert_eq!(answers.borrow().as_slice(), ["cancelled", "cancelled"]);
    // The button deletes.
    let delete: Vec<ElementHandle> = labelled(&window, "영구 삭제", AccessibleRole::Button);
    delete[0].invoke_accessible_default_action();
    assert_eq!(
        answers.borrow().as_slice(),
        ["cancelled", "cancelled", "accepted"]
    );

    // Closed, the panes have the keys again.
    window.set_dialog(DialogKind::None);
    chord(&window, &[&down]);
    assert_eq!(keys.borrow().as_slice(), [down]);
}

#[test]
fn a_confirm_is_answered_from_the_keyboard_on_the_button_it_is_on() {
    let window = window();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&answers);
    window.on_confirm_accepted(move || record.borrow_mut().push("accepted"));
    let record = Rc::clone(&answers);
    window.on_dialog_cancelled(move || record.borrow_mut().push("cancelled"));
    let show = |danger: bool, count: usize| {
        window.set_dialog(DialogKind::None);
        window.set_confirm_view(ConfirmView {
            // Each confirm is a new one.
            serial: i32::try_from(count).expect("a small count"),
            title: "영구 삭제".into(),
            message: format!("항목 {count}개를 영구 삭제할까요? 되돌릴 수 없습니다.").into(),
            ok_text: "영구 삭제".into(),
            danger,
            ..ConfirmView::default()
        });
        window.set_dialog(DialogKind::Confirm);
        // Runs the dialog's `changed` handlers.
        slint::platform::update_timers_and_animations();
    };
    let key = |key: Key| char::from(key).to_string();
    let (tab, back, space, enter) = (
        key(Key::Tab),
        key(Key::Backtab),
        " ".to_owned(),
        key(Key::Return),
    );

    // A danger confirm starts on 취소: Space and Enter answer No there.
    show(true, 1);
    chord(&window, &[&space]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), ["cancelled", "cancelled"]);
    // Tab goes to the delete button, and Space or Enter there deletes.
    chord(&window, &[&tab]);
    chord(&window, &[&space]);
    assert_eq!(answers.borrow().last(), Some(&"accepted"));
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().len(), 4);
    assert_eq!(answers.borrow().last(), Some(&"accepted"));
    // Tab past the last button and Shift+Tab come round to 취소.
    chord(&window, &[&tab]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().last(), Some(&"cancelled"));
    chord(&window, &[&back]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().last(), Some(&"accepted"));
    chord(&window, &[&back]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().last(), Some(&"cancelled"));

    // A new confirm starts on 취소 again.
    chord(&window, &[&tab]);
    answers.borrow_mut().clear();
    show(true, 2);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), ["cancelled"]);

    // Any other confirm is on no button: Enter is Yes, Space nothing, until Tab picks one.
    answers.borrow_mut().clear();
    show(false, 3);
    chord(&window, &[&space]);
    assert_eq!(answers.borrow().as_slice(), Vec::<&str>::new());
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), ["accepted"]);
    chord(&window, &[&tab]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), ["accepted", "cancelled"]);
}

#[test]
fn a_confirm_with_a_checkbox_flips_it_by_the_pointer_and_from_the_keyboard() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_confirm_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let record = calls.clone();
    window.on_confirm_check_toggled(move || record.note("toggled"));
    let label = "문서 폴더에 설정 백업";
    let show = |checked: bool| {
        window.set_confirm_view(ConfirmView {
            // The same confirm all along: a flip of its checkbox keeps its number.
            serial: 1,
            title: "앱 완전 삭제".into(),
            message: "이 컴퓨터에서 앱을 지웁니다.".into(),
            lines: ModelRc::new(slint::VecModel::from(vec!["삭제: /a".into()])),
            ok_text: "완전 삭제".into(),
            danger: true,
            check_text: label.into(),
            checked,
            ..ConfirmView::default()
        });
        window.set_dialog(DialogKind::Confirm);
        slint::platform::update_timers_and_animations();
    };
    show(false);
    // The pointer flips it, and the box shows what Rust says it is.
    let boxes = labelled(&window, label, AccessibleRole::Checkbox);
    assert_eq!(boxes.len(), 1);
    assert_eq!(boxes[0].accessible_checked(), Some(false));
    boxes[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["toggled"]);
    show(true);
    assert_eq!(
        labelled(&window, label, AccessibleRole::Checkbox)[0].accessible_checked(),
        Some(true)
    );

    // From the keyboard: a danger confirm starts on 취소, Tab goes to the delete button and then
    // to the checkbox, and Space there flips it without answering the question.
    let key = |key: Key| char::from(key).to_string();
    let (tab, back, enter) = (key(Key::Tab), key(Key::Backtab), key(Key::Return));
    let space = " ".to_owned();
    chord(&window, &[&tab]);
    chord(&window, &[&tab]);
    chord(&window, &[&space]);
    assert_eq!(calls.take(), ["toggled"]);
    // Rust flips it and the dialog gets the new view: the keys stay on the checkbox.
    show(false);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["toggled"]);
    // Tab comes round to 취소; Shift+Tab goes back to the checkbox.
    chord(&window, &[&tab]);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["cancelled"]);
    chord(&window, &[&back]);
    chord(&window, &[&space]);
    assert_eq!(calls.take(), ["toggled"]);
    // A confirm without a checkbox has no such stop: Tab goes 취소, the button, 취소.
    window.set_confirm_view(ConfirmView {
        serial: 2,
        title: "영구 삭제".into(),
        message: "항목 1개를 영구 삭제할까요?".into(),
        ok_text: "영구 삭제".into(),
        danger: true,
        ..ConfirmView::default()
    });
    slint::platform::update_timers_and_animations();
    assert!(labelled(&window, label, AccessibleRole::Checkbox).is_empty());
    chord(&window, &[&tab]);
    chord(&window, &[&tab]);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["cancelled"]);
}

#[test]
fn the_question_before_the_end_offers_the_tray_as_its_main_answer() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_confirm_accepted(move || record.note("quit"));
    let record = calls.clone();
    window.on_confirm_alternative(move || record.note("tray"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("stay"));
    window.set_confirm_view(ConfirmView {
        title: "끝낼까요?".into(),
        message: "진행 중인 작업 1개가 있습니다.\n끝내면 다음 실행 때 이어서 할 수 있습니다."
            .into(),
        question: "작업이 끝날 때까지 트레이에서 계속할까요?".into(),
        ok_text: "끝내기".into(),
        alt_text: "트레이에서 계속".into(),
        ..ConfirmView::default()
    });
    window.set_dialog(DialogKind::Confirm);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        labelled(
            &window,
            "작업이 끝날 때까지 트레이에서 계속할까요?",
            AccessibleRole::Text
        )
        .len(),
        1
    );
    for label in ["취소", "끝내기", "트레이에서 계속"] {
        assert_eq!(
            labelled(&window, label, AccessibleRole::Button).len(),
            1,
            "{label}"
        );
    }
    let key = |key: Key| char::from(key).to_string();
    let (tab, back, enter) = (key(Key::Tab), key(Key::Backtab), key(Key::Return));
    // Enter before Tab is the main answer: the jobs go on behind the tray.
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["tray"]);
    // Tab goes round the three: 취소, 끝내기, 트레이에서 계속, and 취소 again.
    for (presses, answer) in [(1, "stay"), (1, "quit"), (1, "tray"), (1, "stay")] {
        for _ in 0..presses {
            chord(&window, &[&tab]);
        }
        chord(&window, &[&enter]);
        assert_eq!(calls.take(), [answer]);
    }
    // Shift+Tab goes back.
    chord(&window, &[&back]);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["tray"]);
    // The buttons by the pointer too.
    labelled(&window, "끝내기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["quit"]);
}

/// The window of a new version (PRD 4.3) shows 나중에 in 취소's place, and the keys start on
/// it: it may show by itself while the user types, and Enter alone neither opens the browser
/// nor ends the app. Tab reaches 내려받기 페이지 and 설치하고 다시 시작.
#[test]
fn the_window_of_a_new_version_starts_on_later() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_confirm_accepted(move || record.note("page"));
    let record = calls.clone();
    window.on_confirm_alternative(move || record.note("install"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("later"));
    window.set_confirm_view(ConfirmView {
        title: "새 버전".into(),
        message: "새 버전이 나왔습니다: 앱 0.7.1 (지금 0.6.0)".into(),
        ok_text: "내려받기 페이지".into(),
        alt_text: "설치하고 다시 시작".into(),
        cancel_text: "나중에".into(),
        danger: true,
        ..ConfirmView::default()
    });
    window.set_dialog(DialogKind::Confirm);
    slint::platform::update_timers_and_animations();
    for label in ["나중에", "내려받기 페이지", "설치하고 다시 시작"] {
        assert_eq!(
            labelled(&window, label, AccessibleRole::Button).len(),
            1,
            "{label}"
        );
    }
    assert!(labelled(&window, "취소", AccessibleRole::Button).is_empty());
    let key = |key: Key| char::from(key).to_string();
    let (tab, enter) = (key(Key::Tab), key(Key::Return));
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["later"]);
    for answer in ["page", "install", "later"] {
        chord(&window, &[&tab]);
        chord(&window, &[&enter]);
        assert_eq!(calls.take(), [answer]);
    }
}

#[test]
fn the_picker_of_a_log_has_no_toggle_and_no_conflict_policy() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let record = calls.clone();
    window.on_pick_mode(move |_| record.note("mode"));
    let record = calls.clone();
    window.on_pick_confirmed(move || record.note("confirmed"));
    let record = calls.clone();
    window.on_pick_new_folder(move || record.note("new folder"));
    window.set_pick_view(PickView {
        title: "로그를 어디에 저장할까요?".into(),
        summary: "복사했습니다 · assets → 백업".into(),
        chips: ModelRc::default(),
        confirm_text: "여기에 저장".into(),
        for_log: true,
        can_move: false,
        ..pick_view()
    });
    window.set_dialog(DialogKind::Pick);
    assert_eq!(
        labelled(&window, "로그를 어디에 저장할까요?", AccessibleRole::Text).len(),
        1
    );
    assert!(labelled(&window, "이름이 겹치면", AccessibleRole::Text).is_empty());
    assert!(labelled(&window, "이동", AccessibleRole::RadioButton).is_empty());
    assert_eq!(
        labelled(&window, "여기에 저장", AccessibleRole::Button).len(),
        1
    );
    // Tab passes from 새 폴더 straight to 취소 and to the button.
    let key = |key: Key| char::from(key).to_string();
    let (tab, space) = (key(Key::Tab), " ".to_owned());
    for _ in 0..2 {
        chord(&window, &[&tab]);
    }
    chord(&window, &[&space]);
    chord(&window, &[&tab]);
    chord(&window, &[&space]);
    chord(&window, &[&tab]);
    chord(&window, &[&space]);
    assert_eq!(calls.take(), ["new folder", "cancelled", "confirmed"]);
}

#[test]
fn the_tray_icon_builds_with_its_menu_s_words() {
    i_slint_backend_testing::init_no_event_loop();
    let tray = ui_bridge::new_job_tray().expect("the tray builds");
    tray.set_status("앱\n복사 중 25%".into());
    tray.set_label("25%".into());
    tray.set_all_paused(true);
    assert_eq!(tray.get_status(), "앱\n복사 중 25%");
    assert!(tray.get_all_paused());
    // Without a picture the system shows no icon: the test makes none.
    let calls = Calls::default();
    let record = calls.clone();
    tray.on_open_window(move || record.note("open"));
    tray.invoke_open_window();
    assert_eq!(calls.take(), ["open"]);
}

#[test]
fn the_copies_an_undo_could_not_trash_are_listed_by_their_whole_paths() {
    let window = window();
    let in_backup = |name: &str| {
        VPath::local(std::env::temp_dir().join("백업").join(name)).expect("a local path")
    };
    let copies = vec![in_backup("a.txt"), in_backup("docs")];
    let record = rf_jobs::UndoRecord::Copied {
        created: Vec::new(),
        overwritten: 0,
        at: None,
        by: rf_jobs::CopiedBy::Copy,
    };
    let originals = [in_backup("원본 a.txt"), in_backup("원본 docs")];
    let spec = rf_jobs::DeleteCopiesSpec {
        copies: copies
            .iter()
            .zip(originals)
            .map(|(copy, original)| rf_jobs::CopyOf {
                made: rf_jobs::CreatedItem {
                    path: copy.clone(),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    identity: None,
                },
                original,
            })
            .collect(),
        at: None,
        resumed: false,
    };
    let confirm = rf_ui::dialogs::Confirm::delete_copies(spec, record);
    window.set_confirm_view(ui_bridge::confirm_view(&confirm, 1));
    window.set_dialog(DialogKind::Confirm);
    for copy in &copies {
        assert_eq!(
            labelled(&window, &copy.to_string(), AccessibleRole::Text).len(),
            1,
            "{copy}"
        );
    }
    for text in [
        "복사본을 휴지통으로 보낼 수 없습니다. 원본은 그대로 있습니다.",
        "복사본 2개를 영구 삭제할까요? 되돌릴 수 없습니다.",
    ] {
        assert_eq!(
            labelled(&window, text, AccessibleRole::Text).len(),
            1,
            "{text}"
        );
    }
}

#[test]
fn the_failures_window_shows_whole_paths_wrapped() {
    let window = window();
    // A Windows path has no place to break a line at its `\`; a short line has one line.
    let long = format!(
        "C:\\{}\\a.txt: 권한이 없습니다",
        "VeryLongFolderNameWithoutBreaks".repeat(4)
    );
    let short = "a.txt: 권한이 없습니다".to_owned();
    let failures = rf_ui::dialogs::Failures {
        title: "처리하지 못한 항목".to_owned(),
        lines: vec![long.clone(), short.clone()],
        retry: None,
        spoken: None,
    };
    window.set_message_view(ui_bridge::message_view(&failures, 1));
    window.set_dialog(DialogKind::Message);

    // Each line shows once: the copy the window measures is out of sight.
    let long_line = labelled(&window, &long, AccessibleRole::Text);
    let short_line = labelled(&window, &short, AccessibleRole::Text);
    assert_eq!((long_line.len(), short_line.len()), (1, 1));
    let (long_line, short_line) = (&long_line[0], &short_line[0]);
    // The long one wraps within the list, onto more lines than the short one.
    let list = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::List)
        .find_all()
        .into_iter()
        // The one on top: the dialog's, over the panes' lists.
        .rev()
        .find(|list| {
            let (at, size) = (list.absolute_position(), list.size());
            let line = long_line.absolute_position();
            (at.x..at.x + size.width).contains(&line.x)
                && (at.y..at.y + size.height).contains(&line.y)
        })
        .expect("the list of the window");
    let (list_at, list_size) = (list.absolute_position(), list.size());
    let right = long_line.absolute_position().x + long_line.size().width;
    assert!(
        right <= list_at.x + list_size.width,
        "{right} past the list"
    );
    assert!(long_line.size().height > short_line.size().height);
    // The list is as tall as both lines: nothing to scroll to.
    let bottom = short_line.absolute_position().y + short_line.size().height;
    assert!(
        bottom <= list_at.y + list_size.height,
        "{bottom} below the list"
    );
}

/// The list among the window's lists that holds `line`.
fn list_around(window: &MainWindow, line: &ElementHandle) -> ElementHandle {
    window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::List)
        .find_all()
        .into_iter()
        // The one on top: the dialog's, over the panes' lists.
        .rev()
        .find(|list| {
            let (at, size) = (list.absolute_position(), list.size());
            let line = line.absolute_position();
            (at.x..at.x + size.width).contains(&line.x)
                && (at.y..at.y + size.height).contains(&line.y)
        })
        .expect("the list of the window")
}

#[test]
fn the_preflight_window_fits_its_list_to_wrapped_lines() {
    let window = window();
    // A name with no place to break wraps onto several lines; a short one takes two (its
    // problem, and what happens to it).
    let long_name = format!("{}.txt", "VeryLongFileNameWithoutBreaks".repeat(8));
    let issue = |name: &str| rf_jobs::Issue {
        target: VPath::local(std::env::temp_dir().join(name)).expect("a local path"),
        kind: rf_jobs::IssueKind::NameTooLong { len: 300, max: 255 },
    };
    let question = rf_ui::dialogs::PreflightQuestion {
        id: 1,
        job: rf_jobs::JobId(1),
        issues: vec![issue(&long_name), issue("a.txt")],
    };
    let lines = question.lines();
    window.set_preflight_view(ui_bridge::preflight_view(&question, 1));
    window.set_dialog(DialogKind::Preflight);

    // Each line shows once: the copy the window measures is out of sight.
    let long_line = labelled(&window, &lines[0], AccessibleRole::Text);
    let short_line = labelled(&window, &lines[1], AccessibleRole::Text);
    assert_eq!((long_line.len(), short_line.len()), (1, 1));
    let (long_line, short_line) = (&long_line[0], &short_line[0]);
    let list = list_around(&window, long_line);
    let (list_at, list_size) = (list.absolute_position(), list.size());
    let right = long_line.absolute_position().x + long_line.size().width;
    assert!(
        right <= list_at.x + list_size.width,
        "{right} past the list"
    );
    assert!(long_line.size().height > short_line.size().height);
    // The list is as tall as both lines: nothing to scroll to.
    let bottom = short_line.absolute_position().y + short_line.size().height;
    assert!(
        bottom <= list_at.y + list_size.height,
        "{bottom} below the list"
    );
}

#[test]
fn the_name_dialog_replaces_the_stem() {
    let window = window();
    let edits = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&edits);
    window.on_name_edited(move |text| record.borrow_mut().push(("edited", text.to_string())));
    let record = Rc::clone(&edits);
    window.on_name_accepted(move |text| record.borrow_mut().push(("accepted", text.to_string())));
    window.set_name_view(NameView {
        serial: 0,
        title: "이름 바꾸기".into(),
        initial: "설계안.pdf".into(),
        select_end: i32::try_from("설계안".len()).expect("short"),
        warning: "".into(),
        ok_enabled: false,
    });
    window.set_dialog(DialogKind::Name);
    // Typing replaces the selected stem and keeps the extension; Enter hands the name over.
    chord(&window, &["x"]);
    chord(&window, &[&char::from(Key::Return).to_string()]);
    assert_eq!(
        edits.borrow().as_slice(),
        [
            ("edited", "x.pdf".to_owned()),
            ("accepted", "x.pdf".to_owned())
        ]
    );
    // OK is off until Rust says the name can be used.
    let ok = labelled(&window, "확인", AccessibleRole::Button);
    assert_eq!(ok[0].accessible_enabled(), Some(false));
}

#[test]
fn the_password_window_gives_what_was_typed_and_whether_to_keep_it() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_password_given(move |text, keep| {
        record.borrow_mut().push(format!("{text} {keep}"));
    });
    let record = Rc::clone(&calls);
    window.on_dialog_cancelled(move || record.borrow_mut().push("cancelled".to_owned()));
    let show = |serial: i32, warning: &str, trying: bool| {
        window.set_password_view(PasswordView {
            serial,
            message: "사진.zip은 암호가 있어야 열립니다.".into(),
            warning: warning.into(),
            trying,
            keep: true,
            once: false,
        });
        window.set_dialog(DialogKind::Password);
        slint::platform::update_timers_and_animations();
    };
    let key = |key: Key| char::from(key).to_string();
    let (tab, enter, escape) = (key(Key::Tab), key(Key::Return), key(Key::Escape));
    let field = |window: &MainWindow| labelled(window, "암호", AccessibleRole::TextInput).remove(0);
    let box_of = |window: &MainWindow, label: &str| {
        labelled(window, label, AccessibleRole::Checkbox)
            .remove(0)
            .accessible_checked()
    };

    show(1, "", false);
    // Nothing to give yet.
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), [""; 0]);
    let ok = labelled(&window, "확인", AccessibleRole::Button);
    assert_eq!(ok[0].accessible_enabled(), Some(false));
    // What is typed is not for others to read, until 암호 표시 is on.
    for each in ["p", "w"] {
        chord(&window, &[each]);
    }
    let value = |window: &MainWindow| field(window).accessible_value().map(String::from);
    assert_eq!(value(&window).as_deref(), Some("●●●●●●"));
    chord(&window, &[&tab]);
    chord(&window, &[" "]);
    assert_eq!(value(&window).as_deref(), Some("pw"));
    assert_eq!(box_of(&window, "암호 표시"), Some(true));
    // The next stop keeps it for as long as the app runs, or not.
    assert_eq!(box_of(&window, "앱을 끝낼 때까지 기억"), Some(true));
    chord(&window, &[&tab]);
    chord(&window, &[" "]);
    assert_eq!(box_of(&window, "앱을 끝낼 때까지 기억"), Some(false));
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["pw false"]);

    // While a worker tries it there is nothing to give; Esc still closes.
    show(1, "", true);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), [""; 0]);
    // It was wrong: the window asks again with an empty field that has the keys.
    show(2, "암호가 맞지 않습니다", false);
    let warning = labelled(&window, "암호가 맞지 않습니다", AccessibleRole::Text);
    assert_eq!(warning.len(), 1);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), [""; 0]);
    chord(&window, &["x"]);
    chord(&window, &[&enter]);
    assert_eq!(calls.take(), ["x true"]);
    chord(&window, &[&escape]);
    assert_eq!(calls.take(), ["cancelled"]);
}

#[test]
fn a_name_being_composed_holds_the_name_dialog() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_name_edited(move |text| record.borrow_mut().push(format!("edited {text}")));
    let record = Rc::clone(&calls);
    window.on_name_accepted(move |text| record.borrow_mut().push(format!("accepted {text}")));
    window.set_name_view(NameView {
        serial: 0,
        title: "새 폴더".into(),
        initial: "보고서".into(),
        select_end: 0,
        warning: "".into(),
        ok_enabled: true,
    });
    window.set_dialog(DialogKind::Name);
    slint::platform::update_timers_and_animations();
    let field = || labelled(&window, "새 폴더", AccessibleRole::TextInput).remove(0);
    let ok = || labelled(&window, "확인", AccessibleRole::Button).remove(0);
    let enter = char::from(Key::Return).to_string();
    // Typed at the end of the name, as the cursor is after a click there.
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    chord(&window, &[&char::from(Key::End).to_string()]);
    assert_eq!(ok().accessible_enabled(), Some(true));

    // While a syllable is composed the name is still the one before it, and Rust has heard of
    // no edit: neither the button nor Enter makes a folder with the syllable missing.
    compose(&window, "ㅅ");
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some("보고서"));
    assert_eq!(ok().accessible_enabled(), Some(false));
    ok().invoke_accessible_default_action();
    chord(&window, &[&enter]);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());

    // The input method cancels the composition: the name is as it was, and can be used again.
    compose(&window, "");
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some("보고서"));
    assert_eq!(ok().accessible_enabled(), Some(true));
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());

    // A committed syllable is part of the name, which Enter hands over.
    compose(&window, "ㅅ");
    commit_composition(&window, "서");
    slint::platform::update_timers_and_animations();
    assert_eq!(ok().accessible_enabled(), Some(true));
    chord(&window, &[&enter]);
    assert_eq!(
        calls.borrow().as_slice(),
        ["edited 보고서서", "accepted 보고서서"]
    );
}

fn conflict_view() -> ConflictView {
    ConflictView {
        serial: 1,
        title: "같은 이름의 파일이 이미 있습니다".into(),
        description: "‘설계안.pdf’가 /home/me/백업 에 이미 있습니다.".into(),
        incoming_label: "옮겨 올 파일".into(),
        incoming_name: "설계안.pdf".into(),
        incoming_place: "/home/me/프로젝트".into(),
        incoming_size: "1.2 MB (1,258,291 바이트)".into(),
        incoming_time: "2026-10-25 16:20".into(),
        incoming_newer: true,
        existing_label: "이미 있는 파일".into(),
        existing_name: "설계안.pdf".into(),
        existing_place: "/home/me/백업".into(),
        existing_size: "980 KB (1,003,520 바이트)".into(),
        existing_time: "2026-08-02 11:04".into(),
        can_overwrite: true,
        overwrite_hint: "있던 파일을 옮겨 올 파일로 바꿉니다".into(),
        rename_hint: "‘설계안 (2).pdf’처럼 번호를 붙여 저장합니다".into(),
        warning_once: "있던 파일의 내용은 되살릴 수 없습니다.".into(),
        warning_all: "남은 충돌도 모두 덮어씁니다. 있던 파일의 내용은 되살릴 수 없습니다.".into(),
        // The file that would come is newer, and larger.
        newer_hint: "옮겨 올 파일이 더 최근이라 이 파일은 덮어씁니다".into(),
        newer_overwrites: true,
        size_hint: "크기가 달라 이 파일은 덮어씁니다".into(),
        size_overwrites: true,
        warning_rule_all:
            "남은 충돌도 같은 조건으로 덮어씁니다. 덮어쓴 파일의 내용은 되살릴 수 없습니다.".into(),
        ..ConflictView::default()
    }
}

#[test]
fn the_conflict_dialog_keeps_both_unless_overwrite_is_clicked() {
    let window = window();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&answers);
    window.on_conflict_answered(move |choice, all| record.borrow_mut().push((choice, all)));
    window.set_conflict_view(conflict_view());
    window.set_dialog(DialogKind::Conflict);
    assert_eq!(labelled(&window, "더 최근", AccessibleRole::Text).len(), 1);
    // Keeping both is chosen at first; Enter takes it.
    let rename = labelled(&window, "이름 바꿔 둘 다 두기", AccessibleRole::RadioButton);
    assert_eq!(rename[0].accessible_checked(), Some(true));
    chord(&window, &[&char::from(Key::Return).to_string()]);
    assert_eq!(answers.borrow().as_slice(), [(2, false)]);

    // Overwrite says what it does, and only its button confirms it.
    labelled(&window, "덮어쓰기", AccessibleRole::RadioButton)[0]
        .invoke_accessible_default_action();
    assert_eq!(
        labelled(
            &window,
            "있던 파일의 내용은 되살릴 수 없습니다.",
            AccessibleRole::Text
        )
        .len(),
        1
    );
    chord(&window, &[&char::from(Key::Return).to_string()]);
    assert_eq!(answers.borrow().len(), 1);
    labelled(
        &window,
        "남은 충돌에도 같은 선택 적용",
        AccessibleRole::Checkbox,
    )[0]
    .invoke_accessible_default_action();
    labelled(&window, "덮어쓰기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(answers.borrow().as_slice(), [(2, false), (0, true)]);

    // A new question starts again from keeping both; a file and a folder offer no overwrite.
    window.set_conflict_view(ConflictView {
        serial: 2,
        can_overwrite: false,
        existing_dir: true,
        ..conflict_view()
    });
    let overwrite = labelled(&window, "덮어쓰기", AccessibleRole::RadioButton);
    assert_eq!(overwrite[0].accessible_enabled(), Some(false));
    assert_eq!(
        labelled(&window, "이름 바꿔 둘 다 두기", AccessibleRole::RadioButton)[0]
            .accessible_checked(),
        Some(true)
    );
}

#[test]
fn the_conflict_dialog_offers_the_two_conditional_overwrites() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_conflict_answered(move |choice, all| record.note(format!("answer {choice} {all}")));
    window.set_conflict_view(conflict_view());
    window.set_dialog(DialogKind::Conflict);
    slint::platform::update_timers_and_animations();
    let newer = "더 새 파일만 덮어쓰기";
    let size = "크기가 다를 때만 덮어쓰기";
    let row = |label: &str| labelled(&window, label, AccessibleRole::RadioButton).remove(0);
    let shows = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    let once = "있던 파일의 내용은 되살릴 수 없습니다.";
    let rule_all = "남은 충돌도 같은 조건으로 덮어씁니다. 덮어쓴 파일의 내용은 되살릴 수 없습니다.";

    // Both rows are there, below keeping both, which is still the one chosen; each says what
    // it does to this file.
    let rename = row("이름 바꿔 둘 다 두기");
    assert_eq!(rename.accessible_checked(), Some(true));
    for label in [newer, size] {
        let conditional = row(label);
        assert_eq!(conditional.accessible_enabled(), Some(true));
        assert_eq!(conditional.accessible_checked(), Some(false));
        assert!(conditional.absolute_position().y > rename.absolute_position().y);
    }
    assert_eq!(
        row(newer).accessible_description().as_deref(),
        Some("옮겨 올 파일이 더 최근이라 이 파일은 덮어씁니다")
    );
    assert!(!shows(once) && !shows(rule_all));

    // ↓ goes to 더 새 파일만: it would replace this file, which it says, and Enter alone does
    // not confirm it. The button, which says what it does to this file, does.
    press(&window, Key::DownArrow);
    assert_eq!(row(newer).accessible_checked(), Some(true));
    assert!(shows(once));
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    labelled(&window, "덮어쓰기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["answer 3 false"]);

    // ↓ again, to 크기가 다를 때만, the last row (one more ↓ stays there). With "남은 충돌에도"
    // it says that the rest is decided by the same condition, and answers for all.
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    assert_eq!(row(size).accessible_checked(), Some(true));
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert!(shows(rule_all) && !shows(once));
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 4 true"]);

    // A file that the condition leaves alone: the row says so, nothing is warned of, and the
    // button goes on rather than overwrites. It is still the button's alone to confirm.
    window.set_conflict_view(ConflictView {
        serial: 2,
        newer_hint: "옮겨 올 파일이 더 최근이 아니라 이 파일은 건너뜁니다".into(),
        newer_overwrites: false,
        ..conflict_view()
    });
    slint::platform::update_timers_and_animations();
    row(newer).invoke_accessible_default_action();
    assert!(!shows(once) && !shows(rule_all));
    assert!(labelled(&window, "덮어쓰기", AccessibleRole::Button).is_empty());
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    labelled(&window, "계속", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["answer 3 false"]);

    // A file and a folder: no overwrite of any kind is offered, and the keys stay between
    // skipping and keeping both.
    window.set_conflict_view(ConflictView {
        serial: 3,
        can_overwrite: false,
        existing_dir: true,
        newer_hint: "".into(),
        size_hint: "".into(),
        newer_overwrites: false,
        size_overwrites: false,
        ..conflict_view()
    });
    slint::platform::update_timers_and_animations();
    for label in ["덮어쓰기", newer, size] {
        assert_eq!(row(label).accessible_enabled(), Some(false), "{label}");
    }
    press(&window, Key::DownArrow);
    assert_eq!(row("이름 바꿔 둘 다 두기").accessible_checked(), Some(true));
    press(&window, Key::UpArrow);
    press(&window, Key::UpArrow);
    assert_eq!(row("건너뛰기").accessible_checked(), Some(true));
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 1 false"]);
}

#[test]
fn the_conflict_dialog_fits_its_five_choices_in_the_smallest_window() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_conflict_view(ConflictView {
        items_left: "이 작업에 남은 항목 12개".into(),
        ..conflict_view()
    });
    window.set_dialog(DialogKind::Conflict);
    slint::platform::update_timers_and_animations();
    // Overwriting for all the conflicts shows the longest warning.
    labelled(&window, "덮어쓰기", AccessibleRole::RadioButton)[0]
        .invoke_accessible_default_action();
    labelled(
        &window,
        "남은 충돌에도 같은 선택 적용",
        AccessibleRole::Checkbox,
    )[0]
    .invoke_accessible_default_action();
    let bottom = |element: &ElementHandle| element.absolute_position().y + element.size().height;
    let mut rows: Vec<ElementHandle> = [
        "덮어쓰기",
        "건너뛰기",
        "이름 바꿔 둘 다 두기",
        "더 새 파일만 덮어쓰기",
        "크기가 다를 때만 덮어쓰기",
    ]
    .iter()
    .map(|label| labelled(&window, label, AccessibleRole::RadioButton).remove(0))
    .collect();
    // The rows follow each other without lying over one another, in this order.
    for pair in rows.windows(2) {
        assert!(
            bottom(&pair[0]) <= pair[1].absolute_position().y,
            "{:?} over {:?}",
            pair[0].accessible_label(),
            pair[1].accessible_label()
        );
    }
    // The warning lies below the last row, and the buttons below it, inside the window.
    let last = rows.pop().expect("five rows");
    let warning = labelled(
        &window,
        "남은 충돌도 모두 덮어씁니다. 있던 파일의 내용은 되살릴 수 없습니다.",
        AccessibleRole::Text,
    )
    .remove(0);
    assert!(bottom(&last) <= warning.absolute_position().y);
    for label in ["작업 취소", "덮어쓰기"] {
        let button = labelled(&window, label, AccessibleRole::Button).remove(0);
        assert!(
            bottom(&warning) <= button.absolute_position().y,
            "the warning runs into {label}"
        );
        assert!(
            bottom(&button) <= 560.0,
            "{label} ends at {}",
            bottom(&button)
        );
    }
    let title = labelled(
        &window,
        "같은 이름의 파일이 이미 있습니다",
        AccessibleRole::Text,
    )
    .remove(0);
    assert!(title.absolute_position().y >= 0.0);
}

/// A picker of a move whose target, the other pane's folder, is chosen; the items' own folder
/// is offered too, and cannot be chosen.
fn pick_view() -> PickView {
    let targets = vec![
        PickTarget {
            head: "반대편 패널".into(),
            label: "백업".into(),
            note: "/home/me/작업/백업".into(),
            enabled: true,
            selected: true,
        },
        PickTarget {
            head: "열린 탭".into(),
            label: "원본".into(),
            note: "원래 있던 폴더라 고를 수 없음".into(),
            enabled: false,
            selected: false,
        },
    ];
    let chips: Vec<SharedString> = vec!["설계안.pdf".into(), "assets".into()];
    PickView {
        title: "어디로 이동할까요?".into(),
        summary: "항목 2개 · 파일 1.2 MB와 폴더 1개".into(),
        chips: ModelRc::new(slint::VecModel::from(chips)),
        is_move: true,
        can_move: true,
        target_path: "/home/me/작업/백업".into(),
        can_make_folder: true,
        targets: ModelRc::new(slint::VecModel::from(targets)),
        policy_note: "같은 이름이 있으면 그때 묻습니다".into(),
        space: "남은 공간 212 GB".into(),
        confirm_text: "여기로 이동".into(),
        can_confirm: true,
        ..PickView::default()
    }
}

#[test]
fn the_picker_takes_the_keys_until_it_closes() {
    let window = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_pick_step(move |delta| record.borrow_mut().push(format!("step {delta}")));
    let record = Rc::clone(&calls);
    window.on_pick_enter(move || record.borrow_mut().push("enter".to_owned()));
    let record = Rc::clone(&calls);
    window.on_pick_confirmed(move || record.borrow_mut().push("confirmed".to_owned()));
    let record = Rc::clone(&calls);
    window.on_pick_filter_edited(move |text| record.borrow_mut().push(format!("filter {text}")));
    let record = Rc::clone(&calls);
    window.on_pick_target_clicked(move |i| record.borrow_mut().push(format!("target {i}")));
    let record = Rc::clone(&calls);
    window.on_pick_policy(move |i| record.borrow_mut().push(format!("policy {i}")));
    let record = Rc::clone(&calls);
    window.on_dialog_cancelled(move || record.borrow_mut().push("cancelled".to_owned()));

    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    assert_eq!(
        labelled(&window, "어디로 이동할까요?", AccessibleRole::Text).len(),
        1
    );
    // Letters go to the filter (PICK-04); the arrows and Enter go to Rust, the panes get none.
    let down = char::from(Key::DownArrow).to_string();
    let up = char::from(Key::UpArrow).to_string();
    let enter = char::from(Key::Return).to_string();
    chord(&window, &["백"]);
    chord(&window, &[&down]);
    chord(&window, &[&up]);
    chord(&window, &[&enter]);
    chord(&window, &[&char::from(Key::F5).to_string()]);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["filter 백", "step 1", "step -1", "enter"]
    );
    assert_eq!(keys.borrow().as_slice(), Vec::<String>::new());
    // A click between its parts leaves the keys with the filter: the letters still go there.
    let position = LogicalPosition::new(640.0, 184.0);
    let button = slint::platform::PointerEventButton::Left;
    let shown = window.window();
    shown.dispatch_event(WindowEvent::PointerPressed { position, button });
    shown.dispatch_event(WindowEvent::PointerReleased { position, button });
    chord(&window, &["업"]);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["filter 백업"]
    );

    // The target the items' own folder is shows why it cannot be chosen, and takes no click.
    let items: Vec<ElementHandle> = labelled(&window, "원본", AccessibleRole::ListItem);
    assert_eq!(items[0].accessible_enabled(), Some(false));
    assert_eq!(
        items[0].accessible_description().as_deref(),
        Some("원래 있던 폴더라 고를 수 없음")
    );
    items[0].invoke_accessible_default_action();
    labelled(&window, "백업", AccessibleRole::ListItem)[0].invoke_accessible_default_action();
    labelled(&window, "덮어쓰기", AccessibleRole::RadioButton)[0]
        .invoke_accessible_default_action();
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["target 0", "policy 1"]
    );

    // The button confirms while the target can be chosen; Esc cancels.
    let confirm = labelled(&window, "여기로 이동", AccessibleRole::Button);
    confirm[0].invoke_accessible_default_action();
    window.set_pick_view(PickView {
        can_confirm: false,
        problem: "옮기는 항목 안이라 고를 수 없음".into(),
        ..pick_view()
    });
    let confirm = labelled(&window, "여기로 이동", AccessibleRole::Button);
    assert_eq!(confirm[0].accessible_enabled(), Some(false));
    assert_eq!(
        labelled(
            &window,
            "옮기는 항목 안이라 고를 수 없음",
            AccessibleRole::Text
        )
        .len(),
        1
    );
    chord(&window, &[&char::from(Key::Escape).to_string()]);
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["confirmed", "cancelled"]
    );

    // Closed, the panes have the keys again.
    window.set_dialog(DialogKind::None);
    chord(&window, &[&down]);
    assert_eq!(keys.borrow().as_slice(), [down]);
}

#[test]
fn the_picker_offers_six_policies_and_a_copy_s_box_for_links() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pick_policy(move |policy| record.note(format!("policy {policy}")));
    let record = calls.clone();
    window.on_pick_follow_links_toggled(move || record.note("links"));
    let record = calls.clone();
    window.on_pick_enter(move || record.note("enter"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let links = "링크는 가리키는 것을 복사";
    let boxes = |window: &MainWindow| labelled(window, links, AccessibleRole::Checkbox);

    // A move: the six policies in their order, and no box for links.
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();
    for (number, label) in [
        "물어보기",
        "덮어쓰기",
        "건너뛰기",
        "이름 바꾸기",
        "더 새 파일만 덮어쓰기",
        "크기가 다를 때만 덮어쓰기",
    ]
    .iter()
    .enumerate()
    {
        let segment = labelled(&window, label, AccessibleRole::RadioButton);
        assert_eq!(segment.len(), 1, "{label}");
        segment[0].invoke_accessible_default_action();
        assert_eq!(calls.take(), [format!("policy {number}")], "{label}");
    }
    assert!(boxes(&window).is_empty());
    // With the keys: Tab to 이름이 겹치면 (the filter, the path, 새 폴더, 이동/복사, then it), where →
    // goes on to the policy after the one chosen, up to the last one, and ← back.
    for _ in 0..4 {
        press(&window, Key::Tab);
    }
    for (chosen, key, asked) in [
        (3, Key::RightArrow, 4),
        (4, Key::RightArrow, 5),
        (5, Key::RightArrow, 5),
        (5, Key::LeftArrow, 4),
    ] {
        window.set_pick_view(PickView {
            policy: chosen,
            ..pick_view()
        });
        press(&window, key);
        assert_eq!(calls.take(), [format!("policy {asked}")]);
    }
    // A move has no box: Tab goes from the policies to 취소.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);

    // A copy has the box, off; a click flips it (Rust does), and it shows as Rust says.
    let copying = |follow_links: bool| PickView {
        is_move: false,
        can_follow_links: true,
        follow_links,
        ..pick_view()
    };
    window.set_pick_view(copying(false));
    slint::platform::update_timers_and_animations();
    assert_eq!(boxes(&window).len(), 1);
    assert_eq!(boxes(&window)[0].accessible_checked(), Some(false));
    boxes(&window)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["links"]);
    window.set_pick_view(copying(true));
    assert_eq!(boxes(&window)[0].accessible_checked(), Some(true));
    // With the keys: the click left them in the filter; Tab five times is the box, where Space
    // flips it and Enter is the picker's Enter. Tab once more is 취소.
    for _ in 0..5 {
        press(&window, Key::Tab);
    }
    press(&window, Key::Space);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["links", "enter"]);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);
    // And back with Shift+Tab.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["links"]);
}

#[test]
fn the_picker_stays_under_its_name_window() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_pick_step(move |delta| record.borrow_mut().push(format!("step {delta}")));
    let record = Rc::clone(&calls);
    window.on_pick_filter_edited(move |text| record.borrow_mut().push(format!("filter {text}")));
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    let down = char::from(Key::DownArrow).to_string();

    // A name window over it (its 새 폴더) has the keys; the picker stays in view under it.
    window.set_pick_behind(true);
    window.set_name_view(NameView {
        serial: 0,
        title: "새 폴더".into(),
        initial: "새 폴더".into(),
        select_end: i32::try_from("새 폴더".len()).expect("short"),
        warning: "".into(),
        ok_enabled: true,
    });
    window.set_dialog(DialogKind::Name);
    chord(&window, &[&down]);
    chord(&window, &["x"]);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());
    assert_eq!(
        labelled(&window, "어디로 이동할까요?", AccessibleRole::Text).len(),
        1
    );
    // Back on top, it has them again.
    window.set_dialog(DialogKind::Pick);
    window.set_pick_behind(false);
    chord(&window, &[&down]);
    assert_eq!(calls.borrow().as_slice(), ["step 1"]);
}

#[test]
fn the_theme_follows_the_view_menu() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.invoke_show_theme();
    let theme = window.global::<Theme<'_>>();
    let chosen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&chosen);
    window.on_theme_chosen(move |choice| record.borrow_mut().push(choice));
    let dark_bg = Color::from_rgb_u8(0x15, 0x17, 0x1A);
    let light_bg = Color::from_rgb_u8(0xF6, 0xF7, 0xF9);
    let black = Color::from_rgb_u8(0, 0, 0);

    // The testing backend's system asks for no dark colors: 시스템 설정 따르기 is light, or
    // high contrast where this system asks for it.
    slint::platform::update_timers_and_animations();
    assert_eq!(ui_bridge::shown_theme(&window), tokens_of(0));
    for (choice, bg) in [(2, dark_bg), (1, light_bg), (3, black), (2, dark_bg)] {
        window.set_theme_choice(choice);
        slint::platform::update_timers_and_animations();
        assert_eq!(theme.get_dark(), choice != 1, "theme {choice}");
        assert_eq!(theme.get_bg(), bg, "theme {choice}");
    }

    // The 보기 button opens the menu whose 테마 menu chooses a theme.
    let button = labelled(&window, "보기", AccessibleRole::Button);
    assert_eq!(button.len(), 1);
    let click = |label: &str| {
        ElementHandle::find_by_accessible_label(&window, label)
            .next()
            .unwrap_or_else(|| panic!("the menu shows {label}"))
            .mock_single_click(slint::platform::PointerEventButton::Left);
    };
    button[0].invoke_accessible_default_action();
    click("테마");
    // The menu is a popup window of its own: the element clicks there.
    click("어둡게");
    assert_eq!(chosen.borrow().as_slice(), [2]);
    button[0].invoke_accessible_default_action();
    click("테마");
    click("고대비");
    assert_eq!(chosen.borrow().as_slice(), [2, 3]);
    button[0].invoke_accessible_default_action();
    click("테마");
    click("어둡게");
    assert_eq!(chosen.borrow().as_slice(), [2, 3, 2]);

    // The marks of the menus: the theme chosen, and 숨김 파일 보기 as `show-hidden` says (with
    // the marks of the layout's 툴바, 폴더 트리 and 듀얼 패널, which are on: the toolbar's
    // stays, its button is in it).
    window.set_show_tree(false);
    window.set_dual_pane(false);
    window.set_show_extensions(false);
    let commands = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&commands);
    window.on_command(move |name| record.borrow_mut().push(name.to_string()));
    let open_themes = || {
        button[0].invoke_accessible_default_action();
        click("테마");
        menu_marks(&window)
    };
    // The theme's mark, the toolbar's, and 테마's density, size of text (보통, 100%) and
    // language (시스템 설정 따르기, I18N-01).
    assert_eq!(open_themes(), 5);
    // Choosing the theme that is chosen keeps its mark.
    click("어둡게");
    assert_eq!(chosen.borrow().as_slice(), [2, 3, 2, 2]);
    assert_eq!(open_themes(), 5);
    click("어둡게");
    window.set_show_hidden(true);
    assert_eq!(open_themes(), 6);
    click("어둡게");
    button[0].invoke_accessible_default_action();
    click("숨김 파일 보기");
    assert_eq!(commands.borrow().as_slice(), ["toggle-hidden"]);
}

/// 보기 ▸ 테마 ▸ 표시 밀도: … and 글자 크기: … (THEME-07): each item says its choice to Rust, one
/// mark of each shows, and the window takes its tokens at what Rust sets back at once; 테마 still
/// ends inside the smallest window.
#[test]
fn the_view_menu_chooses_the_density_and_the_size_of_the_text() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.invoke_show_theme();
    let chosen = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&chosen);
    let weak = window.as_weak();
    // Rust, as the controller does: the choice comes back as the window's.
    window.on_density_chosen(move |density| {
        record.borrow_mut().push(format!("density {density}"));
        if let Some(window) = weak.upgrade() {
            window.set_density(density);
        }
    });
    let record = Rc::clone(&chosen);
    let weak = window.as_weak();
    window.on_font_scale_chosen(move |percent| {
        record.borrow_mut().push(format!("scale {percent}"));
        if let Some(window) = weak.upgrade() {
            window.set_font_scale(percent);
        }
    });
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let item = |label: &str| {
        ElementHandle::find_by_accessible_label(&window, label)
            .next()
            .unwrap_or_else(|| panic!("the menu shows {label}"))
    };
    let marked = |label: &str| menu_marked(&window, label);
    let densities = [
        "표시 밀도: 촘촘하게",
        "표시 밀도: 보통",
        "표시 밀도: 넉넉하게",
    ];
    let scales = [
        "글자 크기: 90%",
        "글자 크기: 100%",
        "글자 크기: 115%",
        "글자 크기: 130%",
    ];
    let open = || {
        button.invoke_accessible_default_action();
        item("테마").mock_single_click(slint::platform::PointerEventButton::Left);
    };
    let marks = |want_density: usize, want_scale: usize| {
        for (i, label) in densities.iter().enumerate() {
            assert_eq!(marked(label), i == want_density, "{label}");
        }
        for (i, label) in scales.iter().enumerate() {
            assert_eq!(marked(label), i == want_scale, "{label}");
        }
    };
    open();
    marks(1, 1);
    // The menu is a popup window of its own: the element clicks there.
    item(densities[2]).mock_single_click(slint::platform::PointerEventButton::Left);
    open();
    marks(2, 1);
    item(scales[3]).mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(chosen.borrow().as_slice(), ["density 2", "scale 130"]);
    slint::platform::update_timers_and_animations();
    let roomy = theme::scaled(tokens_of(0), Density::Roomy, FontScale::Largest);
    assert_eq!(ui_bridge::shown_theme(&window), roomy);
    assert_eq!(window.global::<Theme<'_>>().get_row_height(), 40.0);
    open();
    marks(2, 3);
    item(densities[0]).mock_single_click(slint::platform::PointerEventButton::Left);
    open();
    item(scales[0]).mock_single_click(slint::platform::PointerEventButton::Left);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        ui_bridge::shown_theme(&window),
        theme::scaled(tokens_of(0), Density::Compact, FontScale::Smaller)
    );
    open();
    marks(0, 0);
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    // In the smallest window, at the largest look, 테마 ends inside it, and so does the 보기 menu.
    window.set_density(2);
    window.set_font_scale(130);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    slint::platform::update_timers_and_animations();
    // (Taller than the window, a panel scrolls: the keys bring an item into view, 테마 among
    // the menu's items as well.)
    button.invoke_accessible_default_action();
    key_to_item(&window, "테마");
    press(&window, Key::RightArrow);
    key_to_item(&window, scales[3]);
    let end = menu_item_end(&window, scales[3]);
    assert!(end <= 560.0, "테마 ends at {end}px of 560");
    let last = item(scales[3]);
    let at = last.absolute_position();
    assert!(at.x + last.size().width <= 900.0, "{at:?}");
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    button.invoke_accessible_default_action();
    press(&window, Key::End);
    let end = menu_item_end(&window, "설정");
    assert!(end <= 560.0, "the 보기 menu ends at {end}px of 560");
}

#[test]
fn a_path_typed_and_not_entered_holds_the_button() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_pick_confirmed(move || record.borrow_mut().push("confirmed".to_owned()));
    // Rust, as the controller does: a path typed and not entered turns the button off.
    let record = Rc::clone(&calls);
    let weak = window.as_weak();
    window.on_pick_path_edited(move |text| {
        record.borrow_mut().push(format!("edited {text}"));
        if let Some(window) = weak.upgrade() {
            window.set_pick_view(PickView {
                path_edited: true,
                can_confirm: false,
                hint: "Enter로 경로를 먼저 확인하세요".into(),
                ..pick_view()
            });
        }
    });
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();
    let field = || labelled(&window, "대상 경로", AccessibleRole::TextInput).remove(0);
    assert_eq!(
        field().accessible_value().as_deref(),
        Some("/home/me/작업/백업")
    );

    field().set_accessible_value("/home/me/다른 곳");
    slint::platform::update_timers_and_animations();
    labelled(&window, "여기로 이동", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.borrow().as_slice(), ["edited /home/me/다른 곳"]);
    assert_eq!(
        labelled(
            &window,
            "Enter로 경로를 먼저 확인하세요",
            AccessibleRole::Text
        )
        .len(),
        1
    );
    assert_eq!(
        field().accessible_value().as_deref(),
        Some("/home/me/다른 곳")
    );

    // Another folder chosen (or the path found): the field shows the target again.
    window.set_pick_view(pick_view());
    slint::platform::update_timers_and_animations();
    assert_eq!(
        field().accessible_value().as_deref(),
        Some("/home/me/작업/백업")
    );
    labelled(&window, "여기로 이동", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(
        calls.borrow().as_slice(),
        ["edited /home/me/다른 곳", "confirmed"]
    );
}

#[test]
fn an_edit_that_brings_the_target_back_keeps_the_cursor() {
    let window = window();
    let edits = Rc::new(RefCell::new(Vec::new()));
    // Rust, as the controller does: the field is pending while it says another path.
    let record = Rc::clone(&edits);
    let weak = window.as_weak();
    window.on_pick_path_edited(move |text| {
        record.borrow_mut().push(text.to_string());
        if let Some(window) = weak.upgrade() {
            window.set_pick_view(PickView {
                path_edited: text != "/home/me/작업/백업",
                ..pick_view()
            });
        }
    });
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();
    let field = || labelled(&window, "대상 경로", AccessibleRole::TextInput).remove(0);
    field().mock_single_click(slint::platform::PointerEventButton::Left);

    // A character typed at the start and taken back: the field says the target again, and the
    // cursor stays where the typing was.
    // Left arrows rather than Home: on macOS Home does not move a text cursor.
    for _ in "/home/me/작업/백업".chars() {
        chord(&window, &[&char::from(Key::LeftArrow).to_string()]);
    }
    chord(&window, &["x"]);
    chord(&window, &[&char::from(Key::Backspace).to_string()]);
    slint::platform::update_timers_and_animations();
    chord(&window, &["y"]);
    assert_eq!(
        edits.borrow().as_slice(),
        [
            "x/home/me/작업/백업",
            "/home/me/작업/백업",
            "y/home/me/작업/백업"
        ]
    );
}

/// An input method's update of the text being composed (a Korean syllable not yet complete):
/// the text input shows `preedit` at its cursor, outside its `text`.
fn compose(window: &MainWindow, preedit: &str) {
    window
        .window()
        .dispatch_event(WindowEvent::internal(InternalKeyEvent {
            event_type: KeyEventType::UpdateComposition,
            preedit_text: preedit.into(),
            ..InternalKeyEvent::default()
        }));
}

/// The input method's end of a composition with `text`, which goes into the text input.
fn commit_composition(window: &MainWindow, text: &str) {
    let mut event = InternalKeyEvent {
        event_type: KeyEventType::CommitComposition,
        ..InternalKeyEvent::default()
    };
    event.key_event.text = text.into();
    window.window().dispatch_event(WindowEvent::internal(event));
}

#[test]
fn a_name_being_composed_holds_the_button() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&calls);
    window.on_pick_confirmed(move || record.borrow_mut().push("confirmed".to_owned()));
    let record = Rc::clone(&calls);
    window.on_pick_new_folder(move || record.borrow_mut().push("new folder".to_owned()));
    let record = Rc::clone(&calls);
    window.on_pick_path_edited(move |text| record.borrow_mut().push(format!("edited {text}")));
    let record = Rc::clone(&calls);
    window.on_pick_path_entered(move |text| record.borrow_mut().push(format!("entered {text}")));
    let record = Rc::clone(&calls);
    window.on_pick_enter(move || record.borrow_mut().push("enter".to_owned()));
    window.set_pick_view(PickView {
        unentered_hint: "Enter로 경로를 먼저 확인하세요".into(),
        ..pick_view()
    });
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();
    let field = || labelled(&window, "대상 경로", AccessibleRole::TextInput).remove(0);
    let confirm = || labelled(&window, "여기로 이동", AccessibleRole::Button).remove(0);
    // The picker's, after the toolbar's under the scrim.
    let new_folder = || {
        labelled(&window, "새 폴더", AccessibleRole::Button)
            .pop()
            .expect("the picker's 새 폴더")
    };
    let hint = || {
        labelled(
            &window,
            "Enter로 경로를 먼저 확인하세요",
            AccessibleRole::Text,
        )
        .len()
    };
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(confirm().accessible_enabled(), Some(true));

    // While a syllable is composed the field's text is still the old target's path, and Rust
    // has heard of no edit: the buttons are off, so a click cannot send the items there, nor
    // can Enter (on the target's path it confirms).
    compose(&window, "ㄷ");
    slint::platform::update_timers_and_animations();
    assert_eq!(
        field().accessible_value().as_deref(),
        Some("/home/me/작업/백업")
    );
    assert_eq!(confirm().accessible_enabled(), Some(false));
    assert_eq!(new_folder().accessible_enabled(), Some(false));
    assert_eq!(hint(), 1);
    confirm().invoke_accessible_default_action();
    new_folder().invoke_accessible_default_action();
    chord(&window, &[&char::from(Key::Return).to_string()]);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());
    // Nor in the filter field, where Enter confirms too.
    let filter = labelled(&window, "폴더 이름으로 거르기", AccessibleRole::TextInput).remove(0);
    filter.mock_single_click(slint::platform::PointerEventButton::Left);
    compose(&window, "ㅂ");
    chord(&window, &[&char::from(Key::Return).to_string()]);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());
    compose(&window, "");
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    compose(&window, "ㄷ");
    slint::platform::update_timers_and_animations();

    // The input method cancels the composition: the path is the target's again, as Rust has it.
    compose(&window, "");
    slint::platform::update_timers_and_animations();
    assert_eq!(
        field().accessible_value().as_deref(),
        Some("/home/me/작업/백업")
    );
    assert_eq!(confirm().accessible_enabled(), Some(true));
    assert_eq!(new_folder().accessible_enabled(), Some(true));
    assert_eq!(hint(), 0);
    assert_eq!(calls.borrow().as_slice(), Vec::<String>::new());

    // Once a syllable is committed, the edit reaches Rust, which holds the button from then
    // on (`a_path_typed_and_not_entered_holds_the_button`).
    compose(&window, "ㄷ");
    commit_composition(&window, "다");
    slint::platform::update_timers_and_animations();
    assert_eq!(calls.borrow().as_slice(), ["edited /home/me/작업/백업다"]);
    assert_eq!(hint(), 0);
}

#[test]
fn a_folder_the_picker_cannot_take_is_not_selectable_for_screen_readers() {
    let window = window();
    let toggled = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&toggled);
    window.on_pick_tree_toggled(move |index| record.borrow_mut().push(index));
    let rows = Rc::new(slint::VecModel::from(vec![
        rf_ui::TreeRow {
            label: "보관함".into(),
            ..rf_ui::TreeRow::default()
        },
        rf_ui::TreeRow {
            label: "assets".into(),
            depth: 1,
            dimmed: true,
            expandable: true,
            info: "옮기는 항목이라 고를 수 없음".into(),
            ..rf_ui::TreeRow::default()
        },
    ]));
    window.set_pick_view(PickView {
        tree: ModelRc::from(rows),
        ..pick_view()
    });
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();

    let row = |label: &str| {
        let found = labelled(&window, label, AccessibleRole::ListItem);
        assert_eq!(found.len(), 1, "one row {label}");
        found.into_iter().next().expect("a row")
    };
    // Neither is disabled (unset is enabled).
    assert_ne!(row("보관함").accessible_enabled(), Some(false));
    assert_eq!(row("보관함").accessible_item_selectable(), Some(true));
    // It cannot be chosen, but a screen reader can still open it for the folders below.
    assert_ne!(row("assets").accessible_enabled(), Some(false));
    assert_eq!(row("assets").accessible_item_selectable(), Some(false));
    row("assets").invoke_accessible_expand_action();
    assert_eq!(toggled.borrow().as_slice(), [1]);
}

/// What a drag's callbacks told: the payload's id, where, which pane, which row or tab, and
/// the action asked for.
type DropCall = (u64, DropPlace, i32, i32);

/// The centre of the one element labelled `label` with role `role`.
fn centre_of(window: &MainWindow, label: &str, role: AccessibleRole) -> LogicalPosition {
    let found = labelled(window, label, role);
    assert_eq!(found.len(), 1, "one {label}");
    centre(&found[0])
}

fn centre(element: &ElementHandle) -> LogicalPosition {
    let (at, size) = (element.absolute_position(), element.size());
    LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0)
}

fn pointer(window: &MainWindow, event: &str, position: LogicalPosition) {
    let button = slint::platform::PointerEventButton::Left;
    window.window().dispatch_event(match event {
        "press" => WindowEvent::PointerPressed { position, button },
        "release" => WindowEvent::PointerReleased { position, button },
        _ => WindowEvent::PointerMoved { position },
    });
}

/// A press at `from` and a drag past the threshold toward `to`, where it stays.
fn drag_to(window: &MainWindow, from: LogicalPosition, to: LogicalPosition) {
    pointer(window, "press", from);
    for step in [10.0, 20.0, 30.0] {
        pointer(window, "move", LogicalPosition::new(from.x + step, from.y));
    }
    pointer(window, "move", to);
}

/// What the window's drag callbacks were called with.
#[derive(Default)]
struct DragCalls {
    /// Presses and releases of rows: which, pane and row.
    rows: RefCell<Vec<(&'static str, i32, i32)>>,
    checks: RefCell<Vec<DropCall>>,
    drops: RefCell<Vec<DropCall>>,
}

/// A window whose left pane lists the folder `docs` and the file `x.txt`, whose right pane
/// lists the folder `백업` and the file `y.txt`, and whose tree has the place `홈`, with the
/// payload of drag 42. Its callbacks answer as the controller does when the items are in the
/// left pane's folder: the left pane's list takes nothing, every other place takes them as a
/// move, and what shows beside the pointer names the place.
fn drag_window() -> (MainWindow, Rc<DragCalls>, [PaneModels; 2], Rc<TreeRows>) {
    let window = window();
    let left = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("x.txt", EntryKind::File, 10),
    ]);
    let right = listed_pane(vec![
        entry("백업", EntryKind::Dir, 0),
        entry("y.txt", EntryKind::File, 10),
    ]);
    let models = [PaneModels::default(), PaneModels::default()];
    window.set_left_pane(models[0].view(&left, true));
    window.set_right_pane(models[1].view(&right, false));
    let home = VPath::local(std::env::temp_dir().join("home")).expect("a local path");
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots([("홈".to_owned(), home.clone())]);
    let places = [Place {
        label: "홈".to_owned(),
        path: home,
        kind: PlaceKind::Favorite(KnownFolder::Home),
        space: None,
        ejects: None,
    }];
    let tree_rows = Rc::new(TreeRows::default());
    tree_rows.sync(&tree, &places);
    window.set_tree(ModelRc::from(Rc::clone(&tree_rows)));
    window.set_drag_data(ui_bridge::drag_payload(42));

    let calls = Rc::new(DragCalls::default());
    let record = Rc::clone(&calls);
    window
        .on_row_clicked(move |side, i, _, _, _| record.rows.borrow_mut().push(("press", side, i)));
    let record = Rc::clone(&calls);
    window.on_row_released(move |side, i| record.rows.borrow_mut().push(("release", side, i)));
    let record = Rc::clone(&calls);
    let weak = window.as_weak();
    window.on_drop_check(move |data, place, side, i| {
        let call = (ui_bridge::drag_id(&data), place, side, i);
        record.checks.borrow_mut().push(call);
        let refused = side == 0 && place == DropPlace::List;
        if let Some(window) = weak.upgrade() {
            let hint = if refused {
                String::new()
            } else {
                format!("{place:?} {i}")
            };
            window.invoke_drop_hint(hint.into(), false);
        }
        if refused {
            DragAction::None
        } else {
            DragAction::Move
        }
    });
    let record = Rc::clone(&calls);
    window.on_drop_items(move |data, place, side, i| {
        let call = (ui_bridge::drag_id(&data), place, side, i);
        record.drops.borrow_mut().push(call);
        DragAction::Move
    });
    (window, calls, models, tree_rows)
}

#[test]
fn a_row_dragged_onto_the_other_pane_drops_there() {
    let (window, calls, _models, _tree) = drag_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let y_txt = centre_of(&window, "y.txt", AccessibleRole::ListItem);
    // Below the right pane's rows.
    let right_empty = LogicalPosition::new(y_txt.x, y_txt.y + 200.0);
    let last_check = || calls.checks.borrow().last().copied();

    // A click (no drag) presses and releases the row.
    pointer(&window, "move", x_txt);
    pointer(&window, "press", x_txt);
    pointer(&window, "release", x_txt);
    assert_eq!(
        calls.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
        [("press", 0, 1), ("release", 0, 1)]
    );

    // A drag over the other pane: its folder row, then its list below the rows. The payload
    // is the one Rust made.
    drag_to(&window, x_txt, backup);
    assert_eq!(last_check(), Some((42, DropPlace::List, 1, 0)));
    // The list tells the window where the pointer is, in the window's coordinates.
    let pointer_at = || {
        let at = window.global::<DragPointer<'_>>();
        LogicalPosition::new(at.get_x(), at.get_y())
    };
    assert_eq!(pointer_at(), backup);
    // While a place takes it, what the drop would do shows beside the pointer: below and to
    // the right of it, inside the window.
    let hint = labelled(&window, "List 0", AccessibleRole::Text);
    assert_eq!(hint.len(), 1);
    let at = hint[0].absolute_position();
    assert!(
        at.x > backup.x && at.y > backup.y,
        "{at:?} beside {backup:?}"
    );
    let window_width = window
        .window()
        .size()
        .to_logical(window.window().scale_factor())
        .width;
    assert!(at.x + hint[0].size().width <= window_width);
    pointer(&window, "move", right_empty);
    assert_eq!(last_check(), Some((42, DropPlace::List, 1, -1)));
    assert_eq!(pointer_at(), right_empty);
    assert_eq!(labelled(&window, "List 0", AccessibleRole::Text).len(), 0);
    assert_eq!(labelled(&window, "List -1", AccessibleRole::Text).len(), 1);
    // A modifier key asks again from the moment it is pressed, the pointer still: Rust
    // answers with the keys held then.
    let checks = calls.checks.borrow().len();
    let control = char::from(Key::Control).to_string();
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: control.clone().into(),
    });
    assert_eq!(calls.checks.borrow().len(), checks + 1);
    window.window().dispatch_event(WindowEvent::KeyReleased {
        text: control.into(),
    });
    assert_eq!(calls.checks.borrow().len(), checks + 2);
    assert_eq!(last_check(), Some((42, DropPlace::List, 1, -1)));
    pointer(&window, "release", right_empty);
    assert_eq!(
        calls.drops.borrow_mut().drain(..).collect::<Vec<_>>(),
        [(42, DropPlace::List, 1, -1)]
    );
    // The drag took the release: no click of the row, and nothing shows beside the pointer.
    assert_eq!(
        calls.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
        [("press", 0, 1)]
    );
    assert_eq!(labelled(&window, "List -1", AccessibleRole::Text).len(), 0);
}

#[test]
fn a_drop_that_asks_shows_its_menu_until_a_choice_or_esc() {
    let (window, _calls, _models, _tree) = drag_window();
    let chosen = Calls::default();
    let record = chosen.clone();
    window.on_drop_menu_chosen(move |name| record.note(name.to_string()));
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    drag_to(&window, x_txt, backup);
    pointer(&window, "release", backup);
    // As Rust shows it for a drop that asks, after the drop: where the drop was, the menu's
    // panel from the drop's place (the menu the app draws lies where it shows, in the window),
    // and a click on its first item chooses that item.
    window.invoke_show_drop_menu(true, true, true, true);
    let panel = menu_panels(&window)
        .into_iter()
        .next()
        .expect("the menu shows");
    let at = panel.absolute_position();
    assert!(
        (at.x - backup.x).abs() < 0.5 && (at.y - backup.y).abs() < 0.5,
        "the menu shows at the drop: {at:?}, dropped at {backup:?}"
    );
    let first = menu_item(&window, "여기로 이동").expect("the menu shows");
    let (on, size) = (first.absolute_position(), first.size());
    let on_first = LogicalPosition::new(on.x + size.width / 2.0, on.y + size.height / 2.0);
    pointer(&window, "move", on_first);
    pointer(&window, "press", on_first);
    pointer(&window, "release", on_first);
    run_for(300);
    assert_eq!(chosen.take(), ["move"], "the menu shows at the drop");
    for (item, name) in [
        ("여기로 이동", "move"),
        ("여기로 복사", "copy"),
        ("압축해서 넣기", "pack"),
        ("취소", "cancel"),
    ] {
        window.invoke_show_drop_menu(true, true, true, true);
        choose_item(&window, item);
        // Said once: the menu's close after a choice says nothing more.
        run_for(300);
        assert_eq!(chosen.take(), [name], "{item}");
    }
    // Esc closes it, choosing nothing, which the window tells as 취소 once it sees it closed.
    window.invoke_show_drop_menu(true, true, true, true);
    assert!(
        ElementHandle::find_by_accessible_label(&window, "여기로 이동")
            .next()
            .is_some()
    );
    press(&window, Key::Escape);
    assert!(
        ElementHandle::find_by_accessible_label(&window, "여기로 이동")
            .next()
            .is_none()
    );
    run_for(300);
    assert_eq!(chosen.take(), ["cancel"]);
    // So does a click beside it.
    window.invoke_show_drop_menu(true, true, true, true);
    let beside = LogicalPosition::new(backup.x, backup.y + 300.0);
    pointer(&window, "press", beside);
    pointer(&window, "release", beside);
    assert!(
        ElementHandle::find_by_accessible_label(&window, "여기로 이동")
            .next()
            .is_none()
    );
    run_for(300);
    assert_eq!(chosen.take(), ["cancel"]);
    // It offers only what the drag allows: a drag that allows no move (Linux's drops) has no
    // 여기로 이동, one that allows no copy no 여기로 복사.
    let shows = |item: &str| {
        ElementHandle::find_by_accessible_label(&window, item)
            .next()
            .is_some()
    };
    for (moves, copies) in [(false, true), (true, false)] {
        window.invoke_show_drop_menu(moves, copies, true, copies);
        assert_eq!(shows("여기로 이동"), moves);
        assert_eq!(shows("여기로 복사"), copies);
        assert_eq!(shows("압축해서 넣기"), copies);
        assert!(shows("취소"));
        press(&window, Key::Escape);
        run_for(300);
        assert_eq!(chosen.take(), ["cancel"]);
    }
}

/// The left pane of [`drag_window`] shown in `mode`.
fn left_in(window: &MainWindow, models: &[PaneModels; 2], mode: ViewMode) {
    let mut left = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("x.txt", EntryKind::File, 10),
    ]);
    left.active_tab_mut().set_view(FolderView {
        mode,
        ..FolderView::default()
    });
    window.set_left_pane(models[0].view(&left, true));
}

#[test]
fn icons_and_the_list_take_presses_drags_and_menus_as_rows_do() {
    use slint::platform::PointerEventButton;
    let (window, calls, models, _tree) = drag_window();
    let menus = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&menus);
    window.on_row_menu(move |side, i| record.borrow_mut().push((side, i)));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&opened);
    window.on_row_activated(move |side, i| record.borrow_mut().push((side, i)));

    for mode in [
        ViewMode::LargeIcons,
        ViewMode::MediumIcons,
        ViewMode::SmallIcons,
        ViewMode::List,
    ] {
        left_in(&window, &models, mode);
        // One item each, as list items named for screen readers, and no rows of 자세히.
        let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
        let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
        // The keys know the layout: a row of icons holds several, a column of 목록 several.
        assert!(window.get_line_items() > 1, "{mode:?}");
        assert!(window.get_page_rows() >= 1, "{mode:?}");

        // A click presses and releases the item; a double click opens it.
        pointer(&window, "move", x_txt);
        pointer(&window, "press", x_txt);
        pointer(&window, "release", x_txt);
        assert_eq!(
            calls.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
            [("press", 0, 1), ("release", 0, 1)],
            "{mode:?}"
        );
        // Two clicks at once: the testing backend's time stands still.
        for _ in 0..2 {
            pointer(&window, "press", x_txt);
            pointer(&window, "release", x_txt);
        }
        assert_eq!(
            opened.borrow_mut().drain(..).next_back(),
            Some((0, 1)),
            "{mode:?}"
        );
        calls.rows.borrow_mut().clear();
        let item = labelled(&window, "x.txt", AccessibleRole::ListItem).remove(0);
        // A right click asks for the item's menu first.
        item.mock_single_click(PointerEventButton::Right);
        assert_eq!(menus.borrow_mut().drain(..).collect::<Vec<_>>(), [(0, 1)]);
        press(&window, Key::Escape);

        // A drag onto the other pane's folder drops there, with the payload Rust made.
        drag_to(&window, x_txt, backup);
        pointer(&window, "release", backup);
        assert_eq!(
            calls.drops.borrow_mut().drain(..).collect::<Vec<_>>(),
            [(42, DropPlace::List, 1, 0)],
            "{mode:?}"
        );
        // And an item of the other pane onto this pane's folder item asks this list about it.
        let docs = centre_of(&window, "docs", AccessibleRole::ListItem);
        let y_txt = centre_of(&window, "y.txt", AccessibleRole::ListItem);
        drag_to(&window, y_txt, docs);
        assert_eq!(
            calls.checks.borrow().last().copied(),
            Some((42, DropPlace::List, 0, 0)),
            "{mode:?}"
        );
        // The items tell where the pointer is, as the rows of 자세히 do.
        let at = window.global::<DragPointer<'_>>();
        assert_eq!(
            LogicalPosition::new(at.get_x(), at.get_y()),
            docs,
            "{mode:?}"
        );
        pointer(&window, "release", docs);
        calls.rows.borrow_mut().clear();
        calls.drops.borrow_mut().clear();
    }
}

#[test]
fn a_long_folder_makes_only_the_items_on_screen_and_scrolls_to_the_cursor() {
    let window = window();
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&pressed);
    window.on_row_clicked(move |_, i, _, _, _| record.borrow_mut().push(i));
    let mut pane = listed_pane(
        (0..100_000)
            .map(|i| entry(&format!("f{i:05}"), EntryKind::File, 1))
            .collect(),
    );
    let models = PaneModels::default();
    for mode in [ViewMode::MediumIcons, ViewMode::List] {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        window.invoke_scroll_to(0, 0);
        // Only the items on screen exist, in either view.
        assert_eq!(
            labelled(&window, "f00001", AccessibleRole::ListItem).len(),
            1
        );
        assert_eq!(
            labelled(&window, "f50000", AccessibleRole::ListItem).len(),
            0,
            "{mode:?}"
        );
        // Scrolled to an item far away, it is made, and takes a press.
        window.invoke_scroll_to(0, 50_000);
        let far = labelled(&window, "f50000", AccessibleRole::ListItem);
        assert_eq!(far.len(), 1, "{mode:?}");
        assert_eq!(
            labelled(&window, "f00001", AccessibleRole::ListItem).len(),
            0
        );
        // Near its top: in the testing backend the bottom of the list is under the status bar.
        let at = far[0].absolute_position();
        pointer(
            &window,
            "press",
            LogicalPosition::new(at.x + 8.0, at.y + 8.0),
        );
        pointer(
            &window,
            "release",
            LogicalPosition::new(at.x + 8.0, at.y + 8.0),
        );
        assert_eq!(
            pressed.borrow_mut().drain(..).collect::<Vec<_>>(),
            [50_000],
            "{mode:?}"
        );
    }
}

#[test]
fn nothing_drops_where_rust_refuses_and_tabs_and_the_tree_take_drops() {
    let (window, calls, _models, _tree) = drag_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let docs = centre_of(&window, "docs", AccessibleRole::ListItem);

    // Over the pane the items are in nothing takes them, and a release there drops nothing.
    drag_to(&window, x_txt, docs);
    assert_eq!(
        calls.checks.borrow().last().copied(),
        Some((42, DropPlace::List, 0, 0))
    );
    pointer(&window, "release", docs);
    assert_eq!(calls.drops.borrow().as_slice(), []);

    // A tab of the other pane (both show the folder `listed`: it is the one further right),
    // and a row of the tree.
    let tabs = labelled(&window, "listed", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 2, "a tab in each pane");
    let right_tab = tabs
        .iter()
        .map(centre)
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .expect("two tabs");
    let home = centre_of(&window, "홈", AccessibleRole::ListItem);
    for (target, place, side) in [(right_tab, DropPlace::Tab, 1), (home, DropPlace::Tree, 0)] {
        drag_to(&window, x_txt, target);
        // They tell where the pointer is too, for what shows beside it.
        let at = window.global::<DragPointer<'_>>();
        assert_eq!(LogicalPosition::new(at.get_x(), at.get_y()), target);
        assert_eq!(
            labelled(&window, &format!("{place:?} 0"), AccessibleRole::Text).len(),
            1
        );
        pointer(&window, "release", target);
        assert_eq!(
            calls.drops.borrow_mut().drain(..).collect::<Vec<_>>(),
            [(42, place, side, 0)]
        );
    }
}

#[test]
fn a_refused_place_says_why_while_the_drag_stays_over_it() {
    let (window, _calls, _models, _tree) = drag_window();
    // As the controller does: every check tells the window what a drop there does, or why it
    // does nothing there.
    let weak = window.as_weak();
    window.on_drop_check(move |_, place, side, _| {
        let refused = side == 0 && place == DropPlace::List;
        if let Some(window) = weak.upgrade() {
            let hint = if refused {
                "여기에 놓을 수 없습니다: 같은 폴더"
            } else {
                "이동 → 백업"
            };
            window.invoke_drop_hint(hint.into(), refused);
        }
        if refused {
            DragAction::None
        } else {
            DragAction::Move
        }
    });
    let says = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    let shown = || says("여기에 놓을 수 없습니다: 같은 폴더");
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let docs = centre_of(&window, "docs", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    // The toolbar takes no drop.
    let toolbar = LogicalPosition::new(docs.x, 20.0);

    // Over the pane the items are in: the reason shows, and stays while the pointer rests there.
    drag_to(&window, x_txt, docs);
    // Runs what the event loop runs between the moves (timers start).
    slint::platform::update_timers_and_animations();
    assert!(shown());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(5));
    assert!(shown(), "still over the place that refuses");
    // Off to a place that takes no drop, it goes; back over the place, it shows again.
    pointer(&window, "move", toolbar);
    assert!(!shown());
    pointer(&window, "move", docs);
    assert!(shown());
    // A place that takes the drag says what a drop does there instead.
    pointer(&window, "move", backup);
    assert!(!shown());
    assert!(says("이동 → 백업"));
    // The end of the drag takes it away.
    pointer(&window, "move", docs);
    assert!(shown());
    pointer(&window, "release", docs);
    assert!(!shown());
}

/// A pane listing the files `f000`, `f001`, … up to `count` of them.
fn long_pane(count: usize) -> Pane {
    listed_pane(
        (0..count)
            .map(|i| entry(&format!("f{i:03}"), EntryKind::File, 1))
            .collect(),
    )
}

/// Runs the event loop's timers for `ms` milliseconds, in the steps it would take between
/// events.
fn run_for(ms: u64) {
    for _ in 0..ms.div_ceil(30) {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(30));
        slint::platform::update_timers_and_animations();
    }
}

/// The element `id` (`Component::id`) furthest right (or left) in the window, as a pane's.
fn element_of(window: &MainWindow, id: &str, right: bool) -> ElementHandle {
    let mut found: Vec<ElementHandle> = ElementHandle::find_by_element_id(window, id).collect();
    found.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
    let element = if right {
        found.pop()
    } else {
        found.into_iter().next()
    };
    element.unwrap_or_else(|| panic!("{id} in the window"))
}

/// The points just inside the top and the bottom edges of `element`, across its middle.
fn top_and_bottom(element: &ElementHandle) -> (LogicalPosition, LogicalPosition) {
    let (at, size) = (element.absolute_position(), element.size());
    let x = at.x + size.width / 2.0;
    (
        LogicalPosition::new(x, at.y + 6.0),
        LogicalPosition::new(x, at.y + size.height - 6.0),
    )
}

/// Whether the window shows the item `label` (a row of a list, an icon, a row of the tree).
fn shows(window: &MainWindow, label: &str) -> bool {
    !labelled(window, label, AccessibleRole::ListItem).is_empty()
}

/// Counts the times the window asks Rust to look again under the still pointer of a drag.
fn count_moved_under(window: &MainWindow) -> Rc<std::cell::Cell<usize>> {
    let count = Rc::new(std::cell::Cell::new(0));
    let noted = Rc::clone(&count);
    window
        .global::<DragPointer<'_>>()
        .on_moved_under(move || noted.set(noted.get() + 1));
    count
}

#[test]
fn a_drag_held_at_the_bottom_or_the_top_of_a_list_scrolls_it_to_its_end() {
    let (window, _calls, models, _tree) = drag_window();
    let asked = count_moved_under(&window);
    // The right pane lists 60 files, more than it shows.
    window.set_right_pane(models[1].view(&long_pane(60), false));
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let (top, bottom) = top_and_bottom(&element_of(&window, "FileList::list", true));
    assert!(shows(&window, "f000"));
    assert!(!shows(&window, "f059"));

    // DND-08: held within 24px of the bottom, the list scrolls a step at a time, and asks Rust
    // to look again under the still pointer after each, until it shows its last row.
    drag_to(&window, x_txt, bottom);
    assert!(scroll_cue_shows(&window));
    run_for(6000);
    assert!(shows(&window, "f059"));
    assert!(!shows(&window, "f000"));
    let steps = asked.get();
    assert!(steps > 10, "{steps}");
    // At the end it stops.
    assert!(!scroll_cue_shows(&window));
    run_for(1000);
    assert_eq!(asked.get(), steps);
    // Held at the top, it goes back up to the first row.
    pointer(&window, "move", top);
    run_for(6000);
    assert!(shows(&window, "f000"));
    assert!(!shows(&window, "f059"));
    // Away from the edges it stays.
    let middle = LogicalPosition::new(top.x, f32::midpoint(top.y, bottom.y));
    pointer(&window, "move", middle);
    let steps = asked.get();
    run_for(1000);
    assert_eq!(asked.get(), steps);
    // The end of the drag stops it too.
    pointer(&window, "move", bottom);
    run_for(300);
    pointer(&window, "release", bottom);
    let steps = asked.get();
    run_for(1000);
    assert_eq!(asked.get(), steps);
    assert!(!scroll_cue_shows(&window));
}

#[test]
fn the_list_the_items_are_in_scrolls_under_their_drag_too() {
    let (window, _calls, models, _tree) = drag_window();
    // The left pane, whose list takes nothing here (the items are in its folder), lists 60
    // files.
    window.set_left_pane(models[0].view(&long_pane(60), true));
    let first = centre_of(&window, "f001", AccessibleRole::ListItem);
    let (_, bottom) = top_and_bottom(&element_of(&window, "FileList::list", false));
    drag_to(&window, first, bottom);
    run_for(6000);
    assert!(shows(&window, "f059"));

    // A drag that moves on to where nothing takes drops (the toolbar) stops it.
    let (top, _) = top_and_bottom(&element_of(&window, "FileList::list", false));
    pointer(&window, "move", top);
    run_for(300);
    pointer(&window, "move", LogicalPosition::new(top.x, 20.0));
    assert!(!scroll_cue_shows(&window));
    let before = shows(&window, "f040");
    run_for(2000);
    assert_eq!(shows(&window, "f040"), before);
    pointer(&window, "release", LogicalPosition::new(top.x, 20.0));
}

#[test]
fn the_list_the_items_are_in_scrolls_under_their_drag_on_a_scaled_screen() {
    let (window, _calls, models, _tree) = drag_window();
    // 125%, and the left pane at 40% of the room: the right pane starts at a fraction of a
    // pixel, where a place's position plus an event's and the window's own position of one
    // pointer may differ in the last bit.
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.25 });
    window.set_split_share(0.4);
    // The items are in the right pane's folder this time: its list takes nothing.
    window.on_drop_check(|_, _, _, _| DragAction::None);
    window.set_right_pane(models[1].view(&long_pane(60), false));
    let first = centre_of(&window, "f001", AccessibleRole::ListItem);
    let list = element_of(&window, "FileList::list", true);
    let (at, size) = (list.absolute_position(), list.size());
    assert!(at.x.fract() != 0.0, "the right pane starts at {at:?}");
    let middle = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
    drag_to(&window, first, middle);
    assert!(!scroll_cue_shows(&window));
    // Held anywhere along its bottom edge, at fractions of a pixel, the list scrolls: 40 places
    // spread along the same stretch of it, each at another fraction.
    let mut missed = Vec::new();
    for step in 0..40_u16 {
        let step = f32::from(step);
        let held = LogicalPosition::new(
            at.x + 12.0 + step * 6.85,
            at.y + size.height - 3.0 - (step % 9.0) * 2.11,
        );
        pointer(&window, "move", held);
        slint::platform::update_timers_and_animations();
        if !scroll_cue_shows(&window) {
            missed.push(held);
        }
    }
    assert!(
        missed.is_empty(),
        "the list did not scroll at {} of 40 places, as {:?}",
        missed.len(),
        &missed[..missed.len().min(3)]
    );
    pointer(&window, "release", middle);
}

#[test]
fn icons_scroll_up_and_down_and_the_list_view_sideways_under_a_drag() {
    let (window, _calls, models, _tree) = drag_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    for mode in [ViewMode::MediumIcons, ViewMode::List] {
        let mut pane = long_pane(200);
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_right_pane(models[1].view(&pane, false));
        let grid = element_of(&window, "FileGrid::drop", true);
        let (at, size) = (grid.absolute_position(), grid.size());
        // The bottom edge for the icons; the right edge for 목록, which scrolls sideways.
        let edge = if mode == ViewMode::List {
            LogicalPosition::new(at.x + size.width - 6.0, at.y + size.height / 2.0)
        } else {
            LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height - 6.0)
        };
        assert!(shows(&window, "f000"), "{mode:?}");
        assert!(!shows(&window, "f199"), "{mode:?}");
        // Held there, it scrolls to the last item.
        drag_to(&window, x_txt, edge);
        run_for(16_000);
        assert!(!shows(&window, "f000"), "{mode:?}");
        assert!(shows(&window, "f199"), "{mode:?}");
        pointer(&window, "release", edge);
    }
}

#[test]
fn a_drag_held_at_the_bottom_of_the_tree_scrolls_it() {
    let (window, _calls, _models, tree_rows) = drag_window();
    let home = VPath::local(std::env::temp_dir().join("home")).expect("a local path");
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots((0..60).map(|i| (format!("r{i:02}"), home.clone())));
    tree_rows.sync(&tree, &[]);
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let (top, bottom) = top_and_bottom(&element_of(&window, "Sidebar::list", false));
    assert!(shows(&window, "r00"));
    assert!(!shows(&window, "r59"));
    drag_to(&window, x_txt, bottom);
    run_for(6000);
    assert!(shows(&window, "r59"));
    assert!(!shows(&window, "r00"));
    pointer(&window, "move", top);
    run_for(6000);
    assert!(shows(&window, "r00"));
    pointer(&window, "release", top);
}

#[test]
fn the_window_tells_rust_where_a_drag_hovers_nothing_and_when_it_ends() {
    let (window, _calls, _models, _tree) = drag_window();
    let told = Calls::default();
    let record = told.clone();
    window.on_drag_hovers_nothing(move || record.note("nothing"));
    let record = told.clone();
    window.on_drag_ended(move || record.note("ended"));
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let over = || window.global::<DragPointer<'_>>().get_over();
    assert!(!over());

    // Over a place that takes the drag, Rust hears of it there alone.
    drag_to(&window, x_txt, backup);
    assert!(over());
    told.take();
    pointer(&window, "move", backup);
    assert_eq!(told.take(), Vec::<String>::new());
    // Over the toolbar, where nothing takes drops, the window says so; the pointer is still
    // told.
    let toolbar = LogicalPosition::new(backup.x, 20.0);
    pointer(&window, "move", toolbar);
    assert_eq!(told.take(), ["nothing"]);
    let at = window.global::<DragPointer<'_>>();
    assert_eq!(LogicalPosition::new(at.get_x(), at.get_y()), toolbar);
    // The end of the drag is told once.
    pointer(&window, "release", toolbar);
    assert_eq!(told.take(), ["ended"]);
    assert!(!over());

    // Rust ends a drag that the window does not see end (it left the window).
    drag_to(&window, x_txt, backup);
    assert!(over());
    assert!(!labelled(&window, "List 0", AccessibleRole::Text).is_empty());
    window.invoke_drag_gone();
    assert!(!over());
    assert!(labelled(&window, "List 0", AccessibleRole::Text).is_empty());
    pointer(&window, "release", backup);
}

#[test]
fn a_drag_of_rows_is_told_and_ends_with_no_drop_as_it_leaves_the_window() {
    // DND-05 보내기: Rust sees a drag of rows under way (`DragPointer.rows`), and ends Slint's
    // drag before the system's drag carries it on, by telling the window that the pointer left
    // it, as the controller does: no drop, though the last move was over a place that takes it,
    // where a release would drop.
    let (window, calls, models, _tree) = drag_window();
    let told = Calls::default();
    let record = told.clone();
    window.on_drag_ended(move || record.note("ended"));
    let rows = || {
        // As at the top of a turn of the event loop, where the window's change handlers run.
        slint::platform::update_timers_and_animations();
        window.global::<DragPointer<'_>>().get_rows()
    };
    let over = || window.global::<DragPointer<'_>>().get_over();
    for mode in [ViewMode::Details, ViewMode::LargeIcons] {
        left_in(&window, &models, mode);
        let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
        let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
        assert!(!rows(), "{mode:?}");
        // A press is no drag yet.
        pointer(&window, "move", x_txt);
        pointer(&window, "press", x_txt);
        assert!(!rows(), "{mode:?}");
        pointer(&window, "release", x_txt);

        drag_to(&window, x_txt, backup);
        assert!(rows(), "{mode:?}");
        assert!(over(), "{mode:?}");
        assert_eq!(
            calls.checks.borrow().last().copied(),
            Some((42, DropPlace::List, 1, 0)),
            "{mode:?}"
        );
        told.take();
        window.window().dispatch_event(WindowEvent::PointerExited);
        assert_eq!(told.take(), ["ended"], "{mode:?}");
        assert!(calls.drops.borrow().is_empty(), "{mode:?}");
        assert!(!over(), "{mode:?}");
        assert!(!rows(), "{mode:?}");
        // The button let go later (the system's drag had it) drops nothing either.
        pointer(&window, "release", backup);
        assert!(calls.drops.borrow().is_empty(), "{mode:?}");
        assert_eq!(told.take(), Vec::<String>::new(), "{mode:?}");
    }
}

#[test]
fn near_the_right_and_bottom_edges_the_badge_goes_left_of_and_above_the_pointer() {
    let (window, _calls, _models, _tree) = drag_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let list = element_of(&window, "FileList::list", true);
    let (at, size) = (list.absolute_position(), list.size());
    let room = window
        .window()
        .size()
        .to_logical(window.window().scale_factor());
    // The bottom right corner of the right pane's list, by the window's.
    let corner = LogicalPosition::new(at.x + size.width - 4.0, at.y + size.height - 4.0);
    drag_to(&window, x_txt, corner);
    // The badge: its text with 10px on either side, 26px tall around the text's middle.
    let badge = || {
        let text = labelled(&window, "List -1", AccessibleRole::Text).remove(0);
        let (at, size) = (text.absolute_position(), text.size());
        let middle = at.y + size.height / 2.0;
        (
            at.x - 10.0,
            middle - 13.0,
            at.x + size.width + 10.0,
            middle + 13.0,
        )
    };
    let (left, top, right, bottom) = badge();
    // Right of and below the pointer it would not fit.
    let width = right - left;
    assert!(
        corner.x + 16.0 + width + 4.0 > room.width,
        "{corner:?} in {room:?}"
    );
    assert!(
        corner.y + 20.0 + 26.0 + 4.0 > room.height,
        "{corner:?} in {room:?}"
    );
    // So it goes left of the pointer and above it, off what is under it, inside the window.
    assert!(right <= corner.x, "{right} {corner:?}");
    assert!(bottom <= corner.y, "{bottom} {corner:?}");
    assert!(left >= 0.0 && top >= 0.0);
    // Away from the edges it is below and to the right of the pointer, as before.
    let middle = LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
    pointer(&window, "move", middle);
    let (left, top, _, _) = badge();
    assert!(left > middle.x && top > middle.y, "{left} {top} {middle:?}");
    pointer(&window, "release", middle);
}

#[test]
fn a_toast_can_show_for_a_time_of_its_own() {
    let window = window();
    let closed = Calls::default();
    let record = closed.clone();
    window.on_notice_closed(move |token| record.note(token.to_string()));
    let shown = || !labelled(&window, "항목 1개를 옮겼습니다", AccessibleRole::Text).is_empty();
    // DND-07: the undo of a dragged move is offered for 5 seconds.
    window.invoke_show_toast_for("항목 1개를 옮겼습니다".into(), "되돌리기".into(), 4, 5000);
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(4900));
    assert!(shown());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
    assert!(!shown());
    assert_eq!(closed.take(), ["4"]);
    // The next toast has the usual 8 seconds again.
    window.invoke_show_toast("항목 1개를 옮겼습니다".into(), "".into(), 5);
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(7000));
    assert!(shown());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1200));
    assert!(!shown());
}

#[test]
fn a_drag_carries_the_payload_its_press_made() {
    let (window, calls, _models, _tree) = drag_window();
    // As the controller does: the press readies a drag of the items it selects, and the
    // window has its id before the drag starts.
    let weak = window.as_weak();
    let record = Rc::clone(&calls);
    window.on_row_clicked(move |side, i, _, _, _| {
        record.rows.borrow_mut().push(("press", side, i));
        if let Some(window) = weak.upgrade() {
            let id = 100 + u64::try_from(i).expect("a row");
            window.set_drag_data(ui_bridge::drag_payload(id));
        }
    });
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let docs = centre_of(&window, "docs", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let last_id = || calls.checks.borrow().last().map(|call| call.0);

    drag_to(&window, x_txt, backup);
    assert_eq!(last_id(), Some(101));
    pointer(&window, "release", backup);
    drag_to(&window, docs, backup);
    assert_eq!(last_id(), Some(100));
    pointer(&window, "release", backup);
    assert_eq!(
        calls
            .drops
            .borrow()
            .iter()
            .map(|call| call.0)
            .collect::<Vec<_>>(),
        [101, 100]
    );
}

#[test]
fn a_double_click_on_a_row_opens_it() {
    let (window, calls, _models, _tree) = drag_window();
    let opened = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&opened);
    window.on_row_activated(move |side, i| record.borrow_mut().push((side, i)));
    let y_txt = centre_of(&window, "y.txt", AccessibleRole::ListItem);

    // Two clicks at once (the testing backend's time stands still) in the right pane's
    // second row: the drag area around the row lets them through.
    pointer(&window, "move", y_txt);
    for _ in 0..2 {
        pointer(&window, "press", y_txt);
        pointer(&window, "release", y_txt);
    }
    assert_eq!(opened.borrow().as_slice(), [(1, 1)]);
    assert_eq!(
        calls.rows.borrow().as_slice(),
        [
            ("press", 1, 1),
            ("release", 1, 1),
            ("press", 1, 1),
            ("release", 1, 1)
        ]
    );
    assert!(calls.drops.borrow().is_empty());
}

#[test]
fn panes_stay_as_wide_as_each_other_whatever_their_tabs() {
    let window = window();
    let tabs = |count: usize| {
        let tabs: Vec<rf_ui::TabItem> = (0..count)
            .map(|i| rf_ui::TabItem {
                title: format!("폴더 {i}").into(),
                active: i + 1 == count,
                ..rf_ui::TabItem::default()
            })
            .collect();
        ModelRc::new(slint::VecModel::from(tabs))
    };
    let width = |label: &str| {
        labelled(&window, label, AccessibleRole::Groupbox)
            .first()
            .map_or_else(|| panic!("the {label}"), |pane| pane.size().width)
    };
    for (left, right) in [(1, 1), (3, 2), (12, 1)] {
        window.set_left_pane(PaneView {
            tabs: tabs(left),
            active_tab: i32::try_from(left - 1).expect("a few tabs"),
            ..PaneView::default()
        });
        window.set_right_pane(PaneView {
            tabs: tabs(right),
            active_tab: i32::try_from(right - 1).expect("a few tabs"),
            ..PaneView::default()
        });
        // The strip follows the tab that shows once the change has been taken in.
        slint::platform::update_timers_and_animations();
        let (left_width, right_width) = (width("왼쪽 패널"), width("오른쪽 패널"));
        assert!(
            (left_width - right_width).abs() < 1.0,
            "{left} and {right} tabs: {left_width} and {right_width}"
        );
    }
    // The last of twelve tabs, which shows, is in view in its scrolled strip.
    let shown = labelled(&window, "폴더 11", AccessibleRole::Tab);
    let pane = labelled(&window, "왼쪽 패널", AccessibleRole::Groupbox).remove(0);
    let (tab_x, pane_x) = (shown[0].absolute_position().x, pane.absolute_position().x);
    assert!(
        tab_x >= pane_x && tab_x + shown[0].size().width <= pane_x + pane.size().width,
        "tab at {tab_x}, pane at {pane_x}"
    );
}

/// A window whose left pane has the tabs `기획`, `디자인` and `회의록`, the last one pinned and
/// the first one showing, and whose tab callbacks are noted as lines: `select`, `close` and
/// the menu's commands with the pane and the tab, the drag's `check` and `drop` with the tab's
/// id, the pane and the place in the strip (each taken).
fn tab_window() -> (MainWindow, Calls) {
    tab_window_of(&["기획", "디자인", "회의록"], Some(2), 0)
}

/// A window whose left pane has a tab at each folder of `names` (under the temporary folder),
/// tab `pinned` pinned and tab `shown` showing, its strip scrolled to show it; its tab
/// callbacks are noted as [`tab_window`] notes them.
fn tab_window_of(names: &[&str], pinned: Option<usize>, shown: usize) -> (MainWindow, Calls) {
    let window = window();
    let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
    let (mut pane, _) = Pane::new(at(names[0]), VisibilityFilter::default());
    for name in &names[1..] {
        let _ = pane.add_tab(at(name));
    }
    if let Some(pinned) = pinned {
        pane.tabs_mut()[pinned].set_pinned(true);
    }
    pane.select_tab(shown);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tab_selected(move |side, i| record.note(format!("select {side} {i}")));
    let record = calls.clone();
    window.on_tab_closed(move |side, i| record.note(format!("close {side} {i}")));
    let record = calls.clone();
    window.on_tab_command(move |side, i, name| record.note(format!("{name} {side} {i}")));
    let record = calls.clone();
    window.on_tab_move_check(move |data, side, slot| {
        let id = ui_bridge::tab_id(&data).unwrap_or(0);
        record.note(format!("check {id} {side} {slot}"));
        rf_ui::TabDrop::Moves
    });
    let record = calls.clone();
    window.on_tab_move_dropped(move |data, side, slot| {
        let id = ui_bridge::tab_id(&data).unwrap_or(0);
        record.note(format!("drop {id} {side} {slot}"));
        true
    });
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// As the controller does: a payload of no tab from the start (a drag begins only on a press
/// whose area has one), and the pressed tab's (id 5) once the press has shown it.
fn ready_tab_drags(window: &MainWindow, calls: &Calls) {
    window.set_tab_drag_data(ui_bridge::tab_payload(0));
    let weak = window.as_weak();
    let record = calls.clone();
    window.on_tab_selected(move |side, i| {
        record.note(format!("select {side} {i}"));
        if let Some(window) = weak.upgrade() {
            window.set_tab_drag_data(ui_bridge::tab_payload(5));
        }
    });
}

fn the_tab(window: &MainWindow, title: &str) -> ElementHandle {
    let mut found = labelled(window, title, AccessibleRole::Tab);
    assert_eq!(found.len(), 1, "one tab {title}");
    found.remove(0)
}

/// Clicks the item `title` of the menu that shows ([`menu_item`]).
fn choose_item(window: &MainWindow, title: &str) {
    menu_item(window, title)
        .unwrap_or_else(|| panic!("the menu shows {title}"))
        .mock_single_click(slint::platform::PointerEventButton::Left);
}

/// The item `title` of the menu that shows (the menu the app draws, every menu of the window):
/// its words, then the key after two spaces in brackets, `잘라내기  (Ctrl+X)`, where the item has
/// a key. An item's words are its label and its key its description (the same texts, which the
/// menu shows apart).
fn menu_item(window: &MainWindow, title: &str) -> Option<ElementHandle> {
    menu_rows(window).into_iter().find(|row| {
        let words = row.accessible_label().unwrap_or_default();
        let key = row.accessible_description().unwrap_or_default();
        if key.is_empty() {
            words == title
        } else {
            format!("{words}  ({key})") == title
        }
    })
}

/// The panels of the menu the app draws (THEME-07) that show: the menu, then each sub-menu open
/// below it.
fn menu_panels(window: &MainWindow) -> Vec<ElementHandle> {
    ElementHandle::find_by_element_type_name(window, "MenuFrame")
        .filter(|panel| panel.size().height > 0.0)
        .collect()
}

/// The menu the app draws that shows, by its name for the screen readers (its first panel's);
/// `None` while none does.
fn shown_menu(window: &MainWindow) -> Option<String> {
    menu_panels(window)
        .first()
        .and_then(ElementHandle::accessible_label)
        .map(|name| name.to_string())
}

/// The items of the menu the app draws that show, panel by panel. An item's mark is its state
/// (`accessible-checked`) and its key its description, not texts of their own.
fn menu_rows(window: &MainWindow) -> Vec<ElementHandle> {
    menu_panels(window)
        .iter()
        .flat_map(|panel| {
            panel
                .query_descendants()
                .match_accessible_role(AccessibleRole::ListItem)
                .find_all()
        })
        .collect()
}

/// How many items of the menu the app draws show their marks.
fn menu_marks(window: &MainWindow) -> usize {
    menu_rows(window)
        .iter()
        .filter(|row| row.accessible_checked() == Some(true))
        .count()
}

/// Whether the item `title` of the menu the app draws shows its mark.
fn menu_marked(window: &MainWindow, title: &str) -> bool {
    let row = menu_rows(window)
        .into_iter()
        .find(|row| row.accessible_label().as_deref() == Some(title))
        .unwrap_or_else(|| panic!("the menu shows {title}"));
    row.accessible_checked() == Some(true)
}

/// Keys the item `title` of the deepest panel of the menu the app draws with ↓, as a user
/// would, which scrolls it into view where the panel scrolls.
fn key_to_item(window: &MainWindow, title: &str) {
    for _ in 0..40 {
        let keyed = menu_rows(window).into_iter().any(|row| {
            row.accessible_label().as_deref() == Some(title)
                && row.accessible_item_selected() == Some(true)
        });
        if keyed {
            return;
        }
        press(window, Key::DownArrow);
    }
    panic!("the keys reach {title}");
}

/// Where the item `title` of the menu the app draws ends in the window, checking that it shows
/// whole inside its panel (which clips what it has scrolled out of view) and the window.
fn menu_item_end(window: &MainWindow, title: &str) -> f32 {
    for panel in menu_panels(window) {
        let found = panel
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .into_iter()
            .find(|row| row.accessible_label().as_deref() == Some(title));
        let Some(row) = found else {
            continue;
        };
        let (top, end) = (
            row.absolute_position().y,
            row.absolute_position().y + row.size().height,
        );
        let at = panel.absolute_position().y;
        let shown = window.window();
        let height = shown.size().to_logical(shown.scale_factor()).height;
        assert!(
            top >= at && end <= at + panel.size().height && end <= height,
            "{title} shows whole: {top}..{end} in a panel at {at}, {} tall",
            panel.size().height
        );
        return end;
    }
    panic!("the menu shows {title}");
}

/// How far the item `title` of the menu the app draws ends below the top of its panel.
fn menu_item_depth(window: &MainWindow, title: &str) -> f32 {
    let end = menu_item_end(window, title);
    let panel = menu_panels(window)
        .into_iter()
        .find(|panel| {
            panel
                .query_descendants()
                .match_accessible_role(AccessibleRole::ListItem)
                .find_all()
                .iter()
                .any(|row| row.accessible_label().as_deref() == Some(title))
        })
        .expect("the panel of the item");
    end - panel.absolute_position().y
}

#[test]
fn a_tab_s_menu_closes_copies_pins_and_moves_tabs() {
    use slint::platform::PointerEventButton;
    let (window, calls) = tab_window();
    let menu_of = |title: &str| {
        the_tab(&window, title).mock_single_click(PointerEventButton::Right);
    };
    for (item, call) in [
        ("닫기", "close 0 1"),
        ("다른 탭 닫기", "close-others 0 1"),
        ("복제", "duplicate 0 1"),
        ("고정", "pin 0 1"),
        ("반대 패널로 옮기기", "move-other 0 1"),
    ] {
        // A right click opens the menu; it does not show the tab.
        menu_of("디자인");
        assert_eq!(calls.take(), Vec::<String>::new());
        choose_item(&window, item);
        assert_eq!(calls.take(), [call], "{item}");
    }
    // What does not apply is off: no tab to the right of it that is not pinned, no tab closed.
    for item in ["오른쪽 탭 닫기", "닫은 탭 다시 열기"] {
        menu_of("디자인");
        choose_item(&window, item);
        assert_eq!(calls.take(), Vec::<String>::new(), "{item}");
        press(&window, Key::Escape);
    }
    // The pinned tab's menu unpins it.
    menu_of("회의록");
    choose_item(&window, "고정 풀기");
    assert_eq!(calls.take(), ["pin 0 2"]);

    // The pinned tab has no close button, and a middle click does not close it.
    assert_eq!(
        labelled(&window, "탭 닫기", AccessibleRole::Button).len(),
        2
    );
    assert_eq!(
        the_tab(&window, "회의록")
            .accessible_description()
            .as_deref(),
        Some("고정된 탭")
    );
    the_tab(&window, "회의록").mock_single_click(PointerEventButton::Middle);
    assert_eq!(calls.take(), Vec::<String>::new());
    the_tab(&window, "기획").mock_single_click(PointerEventButton::Middle);
    assert_eq!(calls.take(), ["close 0 0"]);
    // A left press shows the tab.
    the_tab(&window, "디자인").mock_single_click(PointerEventButton::Left);
    assert_eq!(calls.take(), ["select 0 1"]);
}

/// Twelve tabs, `폴더 0` to `폴더 11`, more than the strip shows, tab `shown` showing.
fn full_strip_window(shown: usize) -> (MainWindow, Calls) {
    let names: Vec<String> = (0..12).map(|i| format!("폴더 {i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (window, calls) = tab_window_of(&names, None, shown);
    ready_tab_drags(&window, &calls);
    (window, calls)
}

/// The places Rust was asked about, in order, by the strip of the left pane for tab 5.
fn slots_checked(noted: &[String]) -> Vec<i32> {
    noted
        .iter()
        .filter_map(|call| call.strip_prefix("check 5 0 "))
        .map(|slot| slot.parse().expect("a number"))
        .collect()
}

#[test]
fn a_quick_drag_in_a_full_strip_moves_the_tab_not_the_strip() {
    // The strip shows its first tabs, and could scroll on to the others.
    let (window, calls) = full_strip_window(0);
    let first_x = the_tab(&window, "폴더 0").absolute_position().x;
    let from = centre(&the_tab(&window, "폴더 2"));
    let one = the_tab(&window, "폴더 1");
    let (at, size) = (one.absolute_position(), one.size());
    // The left part of the tab before it: the place before that one.
    let to = LogicalPosition::new(at.x + size.width * 0.25, from.y);

    // A quick drag: a press, then big steps sideways, and a release.
    pointer(&window, "press", from);
    pointer(&window, "move", LogicalPosition::new(from.x - 40.0, from.y));
    pointer(&window, "move", to);
    pointer(&window, "release", to);

    let noted = calls.take();
    assert_eq!(noted.first().map(String::as_str), Some("select 0 2"));
    assert_eq!(
        noted.last().map(String::as_str),
        Some("drop 5 0 1"),
        "{noted:?}"
    );
    let still = the_tab(&window, "폴더 0").absolute_position().x;
    assert!(
        (still - first_x).abs() < 0.5,
        "the strip stays: {first_x} {still}"
    );
}

#[test]
fn a_tab_held_at_an_end_of_a_full_strip_scrolls_it_that_way() {
    // The strip shows its last tabs.
    let (window, calls) = full_strip_window(11);
    let pane = labelled(&window, "왼쪽 패널", AccessibleRole::Groupbox).remove(0);
    let from = centre(&the_tab(&window, "폴더 11"));
    // Just inside the strip's left end.
    let left_end = LogicalPosition::new(pane.absolute_position().x + 14.0, from.y);
    let tick = || {
        for _ in 0..30 {
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(40));
            slint::platform::update_timers_and_animations();
        }
    };

    assert!(!scroll_cue_shows(&window));
    drag_to(&window, from, left_end);
    let at_first = *slots_checked(&calls.take()).last().expect("asked");
    // The end it scrolls toward shows, which also has the window draw again.
    assert!(scroll_cue_shows(&window));
    tick();

    // The tabs before came into view under the pointer, and Rust was asked about each place.
    let slots = slots_checked(&calls.take());
    let last = *slots.last().expect("asked again as the strip moved");
    assert!(last + 2 <= at_first, "{at_first} → {slots:?}");
    // Let go, the strip stops.
    pointer(&window, "release", left_end);
    calls.take();
    tick();
    assert_eq!(slots_checked(&calls.take()), Vec::<i32>::new());
    assert!(!scroll_cue_shows(&window));
}

/// Whether a strip of the window (of tabs or of column heads) shows the end it scrolls toward
/// under a drag held there.
fn scroll_cue_shows(window: &MainWindow) -> bool {
    [
        "Pane::scroll-cue",
        "FileHead::scroll-cue",
        "FileList::scroll-cue",
        "FileGrid::scroll-cue",
        "Sidebar::scroll-cue",
    ]
    .into_iter()
    .flat_map(|id| ElementHandle::find_by_element_id(window, id))
    .any(|cue| cue.computed_opacity() > 0.5)
}

#[test]
fn a_tab_dragged_along_its_strip_or_into_the_other_one_asks_rust_where_it_goes() {
    let (window, calls) = tab_window();
    ready_tab_drags(&window, &calls);
    let first = centre(&the_tab(&window, "기획"));
    let last = the_tab(&window, "회의록");
    let (at, size) = (last.absolute_position(), last.size());
    // The right half of the last tab: the place after it.
    let after_last = LogicalPosition::new(at.x + size.width * 0.75, at.y + size.height / 2.0);
    let before_last = LogicalPosition::new(at.x + size.width * 0.25, after_last.y);

    drag_to(&window, first, after_last);
    let noted = calls.take();
    assert_eq!(noted.first().map(String::as_str), Some("select 0 0"));
    assert_eq!(noted.last().map(String::as_str), Some("check 5 0 3"));
    pointer(&window, "move", before_last);
    assert_eq!(calls.take().last().map(String::as_str), Some("check 5 0 2"));
    // Let go over a tab, whose own place takes dragged rows: the tab goes where the strip
    // said, all the same.
    pointer(&window, "move", after_last);
    calls.take();
    pointer(&window, "release", after_last);
    assert_eq!(calls.take(), ["drop 5 0 3"]);
    drag_to(&window, first, before_last);
    calls.take();
    // The other pane's strip (it has no tabs here: its only place is 0).
    let right_new_tab = labelled(&window, "새 탭", AccessibleRole::Button)
        .into_iter()
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("the right pane's 새 탭");
    let strip = centre(&right_new_tab);
    pointer(
        &window,
        "move",
        LogicalPosition::new(strip.x + 80.0, strip.y),
    );
    assert_eq!(calls.take().last().map(String::as_str), Some("check 5 1 0"));
    pointer(
        &window,
        "release",
        LogicalPosition::new(strip.x + 80.0, strip.y),
    );
    assert_eq!(calls.take().last().map(String::as_str), Some("drop 5 1 0"));
}

#[test]
fn the_view_menu_s_tab_items_act_on_the_tab_that_shows() {
    let (window, calls) = tab_window();
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open_tabs = || {
        button.invoke_accessible_default_action();
        choose_item(&window, "탭");
    };
    for (item, call) in [
        ("탭 복제", "duplicate 0 0"),
        ("탭 고정", "pin 0 0"),
        ("탭을 반대 패널로 옮기기", "move-other 0 0"),
        ("탭을 오른쪽으로", "move-right 0 0"),
        ("다른 탭 닫기", "close-others 0 0"),
        ("오른쪽 탭 닫기", "close-right 0 0"),
    ] {
        open_tabs();
        choose_item(&window, item);
        assert_eq!(calls.take(), [call], "{item}");
    }
    // The first tab cannot go further left, and no closed tab is there to reopen.
    for item in ["탭을 왼쪽으로", "닫은 탭 다시 열기"] {
        open_tabs();
        choose_item(&window, item);
        assert_eq!(calls.take(), Vec::<String>::new(), "{item}");
        press(&window, Key::Escape);
        press(&window, Key::Escape);
    }
}

#[test]
fn the_filter_box_hands_over_what_is_typed_and_esc_clears_it() {
    let window = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    let edits = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&edits);
    window.on_filter_edited(move |text| record.borrow_mut().push(text.to_string()));
    let record = Rc::clone(&edits);
    window.on_filter_cleared(move || record.borrow_mut().push("cleared".to_owned()));
    let field = || labelled(&window, "이 폴더에서 거르기", AccessibleRole::TextInput).remove(0);
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    chord(&window, &["a"]);
    chord(&window, &["b"]);
    assert_eq!(edits.borrow().as_slice(), ["a", "ab"]);
    // The keys it takes are not shortcuts of the panes meanwhile.
    chord(&window, &[&char::from(Key::Delete).to_string()]);
    assert_eq!(keys.borrow().as_slice(), Vec::<String>::new());
    // Esc empties it, and the panes have the keys again.
    chord(&window, &[&char::from(Key::Escape).to_string()]);
    assert_eq!(edits.borrow().as_slice(), ["a", "ab", "cleared"]);
    assert_eq!(field().accessible_value().as_deref(), Some(""));
    chord(&window, &["x"]);
    assert_eq!(keys.borrow().as_slice(), ["x"]);
    // It shows the active pane's filter when that is another.
    window.invoke_show_filter("보고".into());
    assert_eq!(field().accessible_value().as_deref(), Some("보고"));
}

/// The chips of a filter by a label and three tags, one of them as long as it can be.
fn worn_chips(words: &Localizer) -> Vec<WornChip> {
    let long = "가나다라마바사아자차카타파하".repeat(3);
    let names = [
        ("label", "중요", "no"),
        ("tag", "여행", "yes"),
        ("tag", "2026년 결산 자료", "no"),
        ("tag", long.as_str(), "no"),
    ];
    names
        .map(|(what, name, to)| {
            let say = |part: &str| {
                let args = [("name", name.into()), ("ko-to", to.into())];
                words.text(&format!("filter-{part}-{what}"), &args)
            };
            WornChip {
                text: say("chip"),
                says: say("says"),
                drops: say("drop"),
            }
        })
        .into()
}

/// What the rows are filtered by of their labels and tags shows beside the filter box: each chip tells a
/// screen reader what it does, and its button takes it off. Esc in the box clears them with the text.
#[test]
fn a_filter_by_labels_shows_as_chips_beside_the_box() {
    use slint::platform::PointerEventButton;
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_filter_chip_dropped(move |index| record.note(format!("drop {index}")));
    let record = calls.clone();
    window.on_filter_cleared(move || record.note("cleared"));
    let record = calls.clone();
    window.on_filter_edited(move |text| record.note(format!("filter {text}")));
    let chips = worn_chips(&Localizer::new(Lang::Ko));
    let shows = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
    assert!(!shows("라벨 중요로 거르는 중"));

    ui_bridge::show_chips(&window, chips[..2].to_vec());
    settle_toolbar(&window);
    assert!(shows("라벨 중요로 거르는 중") && shows("태그 여행으로 거르는 중"));
    let button = |label: &str| labelled(&window, label, AccessibleRole::Button).remove(0);
    button("태그 여행 거르기 끄기").mock_single_click(PointerEventButton::Left);
    button("라벨 중요 거르기 끄기").invoke_accessible_default_action();
    assert_eq!(calls.take(), ["drop 1", "drop 0"]);
    window.invoke_focus_filter();
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cleared"]);

    ui_bridge::show_chips(&window, Vec::new());
    slint::platform::update_timers_and_animations();
    assert!(!shows("라벨 중요로 거르는 중"));
}

/// The toolbar keeps its buttons and the filter box inside the window with any number of chips, which have a
/// part of it that scrolls: with every size of text, in both languages, from the narrowest window to one that
/// has room for everything.
#[test]
fn the_chips_leave_the_toolbar_its_room() {
    let window = window();
    ui_bridge::follow_theme(&window);
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        let chips = worn_chips(&words);
        for (density, scale) in [(0, 90), (1, 100), (1, 115), (2, 130)] {
            show_look(&window, density, scale);
            for shown in [0, 1, 4] {
                ui_bridge::show_chips(&window, chips[..shown].to_vec());
                for width in [900, 950, 1000, 1200, 1400, 1600, 1800] {
                    let what = format!("{lang:?} {density} {scale} %, {shown} chips, {width}px");
                    let width = f32::from(u16::try_from(width).expect("a width"));
                    window.window().set_size(LogicalSize::new(width, 560.0));
                    settle_toolbar(&window);
                    let sides = the_toolbar_is_whole(&window, &words, width, &what);
                    if shown > 0 {
                        the_chips_lie_between(&window, &words, sides, &what);
                    }
                }
            }
        }
    }
}

/// Lets the toolbar find its form: chips that came or went are in the window a turn of its loop later, and it
/// measures itself anew in the one after.
fn settle_toolbar(window: &MainWindow) {
    for _ in 0..3 {
        // Looking for an element brings those of a changed list into the window, as drawing does.
        labelled(window, "", AccessibleRole::Button);
        slint::platform::update_timers_and_animations();
    }
}

/// Where `element` starts and ends, from the left.
fn sides_of(element: &ElementHandle) -> (f32, f32) {
    let at = element.absolute_position().x;
    (at, at + element.size().width)
}

/// From left to right: 실행 취소, 보기, and the filter box with the button of its menu, all inside the window of
/// this width. What lies between 보기 and the box is what this tells.
fn the_toolbar_is_whole(
    window: &MainWindow,
    words: &Localizer,
    width: f32,
    what: &str,
) -> (f32, f32) {
    let find = |key: &str, role| sides_of(&labelled(window, &words.text(key, &[]), role).remove(0));
    let in_order = [
        find("command-undo", AccessibleRole::Button),
        find("toolbar-view", AccessibleRole::Button),
        find("toolbar-filter", AccessibleRole::TextInput),
        find("filter-menu-name", AccessibleRole::Button),
    ];
    for pair in in_order.windows(2) {
        assert!(pair[0].1 <= pair[1].0 + 0.5, "{what}: {in_order:?}");
    }
    assert!(in_order[3].1 <= width, "{what}: {in_order:?}");
    (in_order[1].1, in_order[2].0)
}

/// The chips' part of the toolbar is between these two places, and the first chip shows whole there.
fn the_chips_lie_between(window: &MainWindow, words: &Localizer, sides: (f32, f32), what: &str) {
    let part = sides_of(&element_of(window, "FilterChips::view", false));
    assert!(
        sides.0 <= part.0 && part.1 <= sides.1,
        "{what}: {part:?} in {sides:?}"
    );
    let first = words.text("filter-drop-label", &[("name", "중요".into())]);
    let first = sides_of(&labelled(window, &first, AccessibleRole::Button).remove(0));
    assert!(first.1 <= part.1 + 0.5, "{what}: {first:?} in {part:?}");
}

#[test]
fn enter_while_a_syllable_is_composed_does_not_take_the_path() {
    let window = window();
    let entered = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&entered);
    window.on_path_entered(move |side, text| record.borrow_mut().push((side, text.to_string())));
    let mut view = window.get_left_pane();
    view.path_text = "/start".into();
    window.set_left_pane(view);
    window.invoke_edit_path(0);
    let enter = char::from(Key::Return).to_string();
    compose(&window, "ㅅ");
    chord(&window, &[&enter]);
    assert_eq!(entered.borrow().as_slice(), Vec::<(i32, String)>::new());
    commit_composition(&window, "사");
    chord(&window, &[&enter]);
    assert_eq!(entered.borrow().as_slice(), [(0, "사".to_owned())]);
}

/// The text of a special key.
fn special(key: Key) -> String {
    char::from(key).to_string()
}

/// Presses `key` alone, then with Shift (Shift+Tab arrives as Tab with Shift held).
fn press(window: &MainWindow, key: Key) {
    chord(window, &[&special(key)]);
}

fn press_shifted(window: &MainWindow, key: Key) {
    chord(window, &[&special(Key::Shift), &special(key)]);
}

/// Records each call of a dialog's callbacks as a line, in order.
#[derive(Clone, Default)]
struct Calls(Rc<RefCell<Vec<String>>>);

impl Calls {
    fn note(&self, call: impl Into<String>) {
        self.0.borrow_mut().push(call.into());
    }

    fn take(&self) -> Vec<String> {
        self.0.borrow_mut().drain(..).collect()
    }
}

#[test]
fn the_toolbar_and_the_tabs_say_the_keys_of_their_commands() {
    let window = window();
    let description = |label: &str| {
        labelled(&window, label, AccessibleRole::Button)[0]
            .accessible_description()
            .map(|text| text.to_string())
    };
    let cases = [
        ("뒤로", "Alt+←", "⌘["),
        ("위로", "Alt+↑", "⌘↑"),
        ("새 폴더", "Ctrl+Shift+N", "⇧⌘N"),
        ("복사…", "F7", "F7"),
        ("이동…", "F8", "F8"),
        ("삭제", "Delete", "⌘⌫"),
        ("이름 바꾸기", "F2", "↩"),
        ("되돌리기", "Ctrl+Z", "⌘Z"),
        ("보기", "F10", "⌘J"),
        ("새 탭", "Ctrl+T", "⌘T"),
    ];
    for (os, column) in [(Os::Windows, 1), (Os::MacOs, 2), (Os::Other, 1)] {
        ui_bridge::show_shortcuts(&window, os);
        // The tab menus' keys.
        let shown = window.global::<rf_ui::Shortcuts<'_>>();
        let tab_keys = [
            shown.get_reopen_tab(),
            shown.get_move_tab_left(),
            shown.get_move_tab_right(),
        ];
        let wanted = if column == 1 {
            ["Ctrl+Shift+T", "Ctrl+Shift+PageUp", "Ctrl+Shift+PageDown"]
        } else {
            ["⇧⌘T", "⇧⌘←", "⇧⌘→"]
        };
        assert_eq!(tab_keys.map(|key| key.to_string()), wanted, "{os:?}");
        for case in cases {
            let keys = if column == 1 { case.1 } else { case.2 };
            assert_eq!(
                description(case.0).as_deref(),
                Some(keys),
                "{os:?} {}",
                case.0
            );
        }
    }
}

/// The toolbar fits the window at every width, in both languages, a plain theme and one of light, every
/// density and the largest text: its filter box ends inside its edge, and nothing lies over another. 파일
/// 바꾸기, on which files are dropped, keeps its words longest, and says what it is for without them too.
#[test]
fn the_toolbar_fits_every_width_with_the_words_of_its_drop_place() {
    let window = window();
    let asked = Calls::default();
    let record = asked.clone();
    window.on_command(move |name| record.note(name.as_str()));
    let looks = [
        (Lang::Ko, 2, 1, 100),
        (Lang::En, 2, 2, 100),
        (Lang::Ko, 4, 2, 130),
        (Lang::En, 4, 1, 130),
        (Lang::En, 4, 0, 90),
    ];
    for (lang, theme, density, scale) in looks {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        window.set_theme_choice(theme);
        window.set_density(density);
        window.set_font_scale(scale);
        let say = |key: &str| words.text(key, &[]);
        let button = |key: &str| labelled(&window, &say(key), AccessibleRole::Button).remove(0);
        let shows = |key: &str| {
            let (_, left, right, _) = edges(&button(key));
            let inside = |text: &ElementHandle| {
                let (_, x, to, _) = edges(text);
                x >= left && to <= right
            };
            (labelled(&window, &say(key), AccessibleRole::Text).iter()).any(inside)
        };
        let mut words_before = 0;
        for width in (900_u16..=2400).step_by(125) {
            window
                .window()
                .set_size(LogicalSize::new(f32::from(width), 800.0));
            for _ in 0..3 {
                slint::platform::update_timers_and_animations();
            }
            let case = format!("{lang:?} theme {theme} density {density} {scale}% {width}");
            let filter =
                labelled(&window, &say("toolbar-filter"), AccessibleRole::TextInput).remove(0);
            let mut before = 0.0;
            for place in [
                "toolbar-up",
                "command-new-folder",
                "command-rename",
                "command-undo",
                "toolbar-convert",
                "toolbar-select",
                "toolbar-view",
            ] {
                let (_, left, right, _) = edges(&button(place));
                assert!(
                    left >= before,
                    "{case}: {place} starts at {left}, before {before}"
                );
                before = right;
            }
            let (_, left, right, _) = edges(&filter);
            assert!(
                left >= before && right < f32::from(width),
                "{case}: the filter is at {left}..{right}"
            );
            // What goes first comes back last.
            let texts = ["toolbar-convert", "command-rename", "command-undo"].map(shows);
            assert!(texts.is_sorted_by(|a, b| a >= b), "{case}: {texts:?}");
            let count = texts.iter().filter(|shown| **shown).count();
            assert!(count >= words_before, "{case}: {texts:?}");
            words_before = count;
            let convert = button("toolbar-convert");
            let note = convert
                .accessible_description()
                .map(|text| text.to_string());
            assert_eq!(note, Some(say("toolbar-convert-note")), "{case}");
            convert.invoke_accessible_default_action();
            assert_eq!(asked.take(), ["convert"], "{case}");
        }
        assert_eq!(
            words_before, 3,
            "{lang:?} {theme} {scale}: a wide window has every word"
        );
    }
}

/// A drag of rows lights the edge of 파일 바꾸기 from its start, and drops there as on a folder.
#[test]
fn a_row_dragged_onto_the_button_that_converts_drops_there() {
    let (window, calls, _models, _tree) = drag_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let convert = centre_of(&window, "파일 바꾸기", AccessibleRole::Button);
    let over_it = (42, DropPlace::Convert, 0, 0);
    drag_to(&window, x_txt, convert);
    assert_eq!(calls.checks.borrow().last(), Some(&over_it));
    pointer(&window, "release", convert);
    assert_eq!(calls.drops.take(), [over_it]);
}

#[test]
fn the_shortcuts_reach_the_filter_box_and_the_view_menu() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_filter_edited(move |text| record.note(format!("filter {text}")));
    let record = calls.clone();
    window.on_filter_cleared(move || record.note("cleared"));
    let record = calls.clone();
    window.on_theme_chosen(move |choice| record.note(format!("theme {choice}")));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        false
    });

    // The filter takes the keys with what it held selected: what is typed replaces it.
    window.invoke_show_filter("old".into());
    window.invoke_focus_filter();
    chord(&window, &["x"]);
    assert_eq!(calls.take(), ["filter x"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cleared"]);

    // The 보기 menu opens with the keys on it: after the 보기 방식, 정렬 and 열 menus, ↓ goes to
    // the 테마 menu, → opens it, ↓ goes past its themes of light and 내 테마 to 밝게, and Enter takes
    // it.
    window.invoke_show_view_menu();
    for _ in 0..4 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::RightArrow);
    for _ in 0..3 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["theme 1"]);
    // Closed, the keys are the panes' again.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    chord(&window, &["a"]);
    assert_eq!(calls.take(), ["key a"]);
    // ↓ goes to the first item, the 보기 방식 menu, → opens it, ↓ goes to its first item, 썸네일,
    // and Enter takes it.
    let record = calls.clone();
    window.on_command(move |name| record.note(format!("command {name}")));
    window.invoke_show_view_menu();
    press(&window, Key::DownArrow);
    press(&window, Key::RightArrow);
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["command view-thumbnails"]);
    // The sub-menu and the menu have closed: the panes take the keys again.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    chord(&window, &["b"]);
    assert_eq!(calls.take(), ["key b"]);
}

/// A folder that macOS keeps from the app says the way to the settings and has a button to them
/// (MACX-05), over 다시 시도; both fit the narrowest pane at the largest look in both languages. A
/// folder that could not be listed for another reason has 다시 시도 alone.
#[test]
fn a_folder_that_macos_keeps_private_has_a_button_to_the_settings() {
    let (window, _models) = largest_list_menus();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_privacy_settings(move |side| record.note(format!("settings {side}")));
    let record = calls.clone();
    window.on_retry(move |side| record.note(format!("retry {side}")));
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        let say = |key: &str| words.text(key, &[]);
        let refused = |private_folder| {
            window.set_left_pane(PaneView {
                error: say("error-privacy-denied").into(),
                private_folder,
                ..window.get_left_pane()
            });
            slint::platform::update_timers_and_animations();
        };
        refused(true);
        let button = |key: &str| labelled(&window, &say(key), AccessibleRole::Button);
        let text = |key: &str| labelled(&window, &say(key), AccessibleRole::Text).remove(0);
        // From the top: what happened, why, the way to the settings, and the two buttons, all of
        // them inside the pane, over its status bar.
        let shown = [
            text("pane-cannot-open"),
            text("error-privacy-denied"),
            text("pane-privacy-way"),
            button("pane-privacy-settings").remove(0),
            button("pane-retry").remove(0),
        ];
        let pane = labelled(&window, &say("pane-left"), AccessibleRole::Groupbox);
        let (top, left, right, bottom) = edges(&pane[0]);
        let mut above = top;
        for (i, element) in shown.iter().enumerate() {
            let (y, x, end, below) = edges(element);
            assert!(y >= above, "{lang:?} {i}: {y} is over {above}");
            assert!(x >= left && end <= right, "{lang:?} {i}: {x} to {end}");
            above = below;
        }
        assert!(above <= bottom, "{lang:?}: {above} is under {bottom}");
        shown[3].invoke_accessible_default_action();
        shown[4].invoke_accessible_default_action();
        assert_eq!(calls.take(), ["settings 0", "retry 0"]);

        refused(false);
        assert!(button("pane-privacy-settings").is_empty());
        assert_eq!(button("pane-retry").len(), 1);
    }
}

/// In a low pane (the panes one above the other, the job row under them) the page of a folder that
/// macOS keeps from the app leaves its heading and the way in words out before its buttons.
#[test]
fn a_private_folder_keeps_its_buttons_in_a_low_pane() {
    let (window, _calls, _models, _tree) = drag_window();
    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    ui_bridge::follow_theme(&window);
    window.set_dual_pane(true);
    let sizes = [
        ((1200.0, 720.0), 1, 100),
        ((900.0, 560.0), 1, 100),
        ((900.0, 560.0), 2, 130),
    ];
    for ((width, height), density, scale) in sizes {
        window.window().set_size(LogicalSize::new(width, height));
        window.set_density(density);
        window.set_font_scale(scale);
        window.invoke_show_theme();
        for (stacked, job) in [(false, false), (false, true), (true, false), (true, true)] {
            window.set_stacked(stacked);
            window.set_job_rows(if job {
                ModelRc::from(Rc::clone(&rows))
            } else {
                ModelRc::default()
            });
            for lang in [Lang::Ko, Lang::En] {
                let words = Localizer::new(lang);
                ui_bridge::speak_in(&window, &words);
                let say = |key: &str| words.text(key, &[]);
                window.set_left_pane(PaneView {
                    error: say("error-privacy-denied").into(),
                    private_folder: true,
                    ..window.get_left_pane()
                });
                slint::platform::update_timers_and_animations();
                let case = format!("{width}x{height} {scale}% {stacked} {job} {lang:?}");
                let pane = labelled(&window, &say("pane-left"), AccessibleRole::Groupbox);
                let (top, left, right, bottom) = edges(&pane[0]);
                let shown = [
                    ("pane-cannot-open", AccessibleRole::Text),
                    ("error-privacy-denied", AccessibleRole::Text),
                    ("pane-privacy-way", AccessibleRole::Text),
                    ("pane-privacy-settings", AccessibleRole::Button),
                    ("pane-retry", AccessibleRole::Button),
                ]
                .map(|(key, role)| (key, labelled(&window, &say(key), role)));
                for (key, found) in &shown[1..] {
                    assert!(
                        *key == "pane-privacy-way" || found.len() == 1,
                        "{case}: {key}"
                    );
                }
                for (key, element) in shown
                    .iter()
                    .filter_map(|(key, found)| found.first().map(|element| (key, element)))
                {
                    let (y, x, end, below) = edges(element);
                    assert!(
                        y >= top && below <= bottom && x >= left && end <= right,
                        "{case}: {key} {y}..{below} in {top}..{bottom}"
                    );
                }
                // A pane of the usual height tells the way, and in a larger window all of it.
                if !stacked && !job {
                    let first = usize::from(scale != 100);
                    assert!(
                        shown[first..].iter().all(|(_, found)| found.len() == 1),
                        "{case}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_failures_window_is_closed_and_scrolled_from_the_keys() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("closed"));
    let lines: Vec<SharedString> = (1..=60)
        .map(|i| format!("항목 {i}.txt: 권한이 없습니다").into())
        .collect();
    let head: Vec<SharedString> = lines[..12].to_vec();
    window.set_message_view(MessageView {
        serial: 1,
        title: "처리하지 못한 항목".into(),
        lines: ModelRc::new(slint::VecModel::from(lines)),
        head: ModelRc::new(slint::VecModel::from(head)),
        retry: false,
    });
    window.set_dialog(DialogKind::Message);
    // Without something to try again, the window has its one button.
    assert!(labelled(&window, "다시 시도", AccessibleRole::Button).is_empty());
    // Where the second line is: the list makes only the lines it shows, and drops the first one
    // once it is mostly out of view.
    let line_y = || {
        labelled(&window, "항목 2.txt: 권한이 없습니다", AccessibleRole::Text)
            .first()
            .map(|line| line.absolute_position().y)
    };
    let top = line_y().expect("the second line shows");

    // ↓ and ↑ scroll the list by part of a line, Home back to its top; the window stays.
    press(&window, Key::DownArrow);
    assert_eq!(line_y(), Some(top - 24.0));
    press(&window, Key::UpArrow);
    assert_eq!(line_y(), Some(top));
    press(&window, Key::DownArrow);
    press(&window, Key::Home);
    assert_eq!(line_y(), Some(top));
    // PageDown scrolls by the list's height: the line goes out of view.
    press(&window, Key::PageDown);
    assert!(line_y().is_none_or(|y| y < top - 300.0), "{:?}", line_y());
    press(&window, Key::Home);
    assert_eq!(calls.take(), Vec::<String>::new());
    // Tab puts the keys on 확인, which Space presses; Enter and Esc close it too.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Return);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["closed", "closed", "closed"]);
}

#[test]
fn the_failures_window_tries_again_from_its_button_and_the_keys() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("closed"));
    let record = calls.clone();
    window.on_message_retried(move || record.note("retried"));
    let lines: Vec<SharedString> = vec!["a.txt: 권한이 없습니다".into()];
    let show = |retry: bool| {
        window.set_message_view(MessageView {
            serial: i32::from(retry),
            title: "처리하지 못한 항목".into(),
            lines: ModelRc::new(slint::VecModel::from(lines.clone())),
            head: ModelRc::new(slint::VecModel::from(lines.clone())),
            retry,
        });
        window.set_dialog(DialogKind::Message);
        slint::platform::update_timers_and_animations();
    };
    show(true);
    // 다시 시도 is beside 확인, and a click hands over to Rust.
    let retry = labelled(&window, "다시 시도", AccessibleRole::Button);
    assert_eq!(retry.len(), 1);
    let ok = labelled(&window, "확인", AccessibleRole::Button).remove(0);
    assert!(retry[0].absolute_position().x < ok.absolute_position().x);
    retry[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["retried"]);
    // Before Tab, Enter closes (as Esc does): it never tries again by itself.
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["closed"]);
    // Tab: 확인, which Space presses. Tab again: 다시 시도, which Space and Enter press. Tab
    // goes round to 확인, Shift+Tab back.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Escape);
    assert_eq!(
        calls.take(),
        [
            "closed", "retried", "retried", "closed", "retried", "closed"
        ]
    );
    // A list with nothing to try again, in the same window: the button is gone, and the keys
    // are on no button again.
    show(false);
    assert!(labelled(&window, "다시 시도", AccessibleRole::Button).is_empty());
    press(&window, Key::Space);
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["closed"]);
}

fn error_view(serial: i32) -> ErrorView {
    ErrorView {
        serial,
        title: "복사 중 오류가 났습니다".into(),
        item: "/home/me/프로젝트/설계안.pdf".into(),
        reason: "권한이 없습니다".into(),
        items_left: "이 작업에 남은 항목 3개".into(),
        retry_note: "다시 시도는 한 번에 한 항목만 할 수 있습니다".into(),
    }
}

#[test]
fn the_error_window_is_answered_from_its_buttons_and_the_keys() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_error_answered(move |choice, all| record.note(format!("answer {choice} {all}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("closed"));
    let show = |serial: i32| {
        window.set_error_view(error_view(serial));
        window.set_dialog(DialogKind::Error);
        slint::platform::update_timers_and_animations();
    };
    let button = |label: &str| labelled(&window, label, AccessibleRole::Button).remove(0);
    let all = || labelled(&window, "남은 오류에도 같은 선택", AccessibleRole::Checkbox).remove(0);
    let shows = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();

    show(1);
    // What failed and why, and the three answers with the box.
    for text in [
        "복사 중 오류가 났습니다",
        "/home/me/프로젝트/설계안.pdf",
        "권한이 없습니다",
        "이 작업에 남은 항목 3개",
    ] {
        assert!(shows(text), "{text}");
    }
    assert_eq!(all().accessible_checked(), Some(false));
    // The buttons answer: 0 다시 시도, 1 건너뛰기, 2 중단.
    button("다시 시도").invoke_accessible_default_action();
    button("건너뛰기").invoke_accessible_default_action();
    button("중단").invoke_accessible_default_action();
    assert_eq!(
        calls.take(),
        ["answer 0 false", "answer 1 false", "answer 2 false"]
    );
    // The keys start on 다시 시도: Enter and Space press it. Esc closes the window, which Rust
    // takes as leaving the item out.
    press(&window, Key::Return);
    press(&window, Key::Space);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["answer 0 false", "answer 0 false", "closed"]);
    // Tab: the box (Enter does nothing there), 중단, 건너뛰기, and round to 다시 시도.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(
        calls.take(),
        ["answer 2 false", "answer 1 false", "answer 0 false"]
    );

    // The box, flipped with Space: 다시 시도 goes off and says why, Tab passes over it, and
    // the other two answer for the rest too.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(all().accessible_checked(), Some(true));
    assert_eq!(button("다시 시도").accessible_enabled(), Some(false));
    assert!(shows("다시 시도는 한 번에 한 항목만 할 수 있습니다"));
    button("다시 시도").invoke_accessible_default_action();
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 1 true"]);
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 2 true"]);

    // A click on the box while the keys are on 다시 시도 moves them to 건너뛰기.
    show(2);
    assert_eq!(all().accessible_checked(), Some(false));
    all().invoke_accessible_default_action();
    assert_eq!(all().accessible_checked(), Some(true));
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 1 true"]);

    // A new question starts with the box off and the keys on 다시 시도.
    show(3);
    assert_eq!(all().accessible_checked(), Some(false));
    assert_eq!(button("다시 시도").accessible_enabled(), Some(true));
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 0 false"]);
    // A key held down answers once: the window comes back for an item that fails again, and
    // the repeats of the key must not try it again and again.
    let enter = SharedString::from(char::from(Key::Return));
    let send = |event| window.window().dispatch_event(event);
    send(WindowEvent::KeyPressed {
        text: enter.clone(),
    });
    for _ in 0..3 {
        send(WindowEvent::KeyPressRepeated {
            text: enter.clone(),
        });
    }
    send(WindowEvent::KeyReleased { text: enter });
    assert_eq!(calls.take(), ["answer 0 false"]);
}

#[test]
fn recovered_jobs_are_answered_from_the_keys_starting_on_close() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_recovery_chosen(move |i, again| record.note(format!("job {i} {again}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("closed"));
    let show = |rows: &[&str]| {
        let serial = i32::try_from(rows.len()).expect("a few rows");
        let rows: Vec<SharedString> = rows.iter().map(|&row| row.into()).collect();
        window.set_recovery_view(RecoveryView {
            // Each list of jobs is a new one.
            serial,
            title: "끝나지 않은 작업".into(),
            note: "다시 실행하거나 버립니다".into(),
            rows: ModelRc::new(slint::VecModel::from(rows)),
        });
        window.set_dialog(DialogKind::Recovery);
        slint::platform::update_timers_and_animations();
    };
    show(&["복사 a → b", "이동 c → d"]);

    // The keys start on 닫기: Enter drops no job.
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["closed"]);
    // Tab goes round: the first job's 버리기, its 다시 실행, then the second job's.
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["job 0 true"]);
    // An answered job leaves the list, and the keys start again on 닫기: Shift+Tab goes back
    // to the last job's 다시 실행, and once more to its 버리기.
    show(&["이동 c → d"]);
    press_shifted(&window, Key::Tab);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["job 0 false"]);
    // Esc closes it from anywhere.
    press(&window, Key::Tab);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["closed"]);
}

#[test]
fn the_name_window_s_tab_moves_on_and_its_arrows_reach_its_buttons() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_name_edited(move |text| record.note(format!("edited {text}")));
    let record = calls.clone();
    window.on_name_accepted(move |text| record.note(format!("accepted {text}")));
    let record = calls.clone();
    window.on_name_tabbed(move |text, backward| record.note(format!("tabbed {text} {backward}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_name_view(NameView {
        serial: 0,
        title: "이름 바꾸기".into(),
        initial: "보고서".into(),
        select_end: 0,
        warning: "".into(),
        ok_enabled: true,
    });
    window.set_dialog(DialogKind::Name);
    slint::platform::update_timers_and_animations();

    // Tab and Shift+Tab hand the name over, for the next item or the one before (OPS-02): Rust
    // decides what comes of it.
    press(&window, Key::Tab);
    press_shifted(&window, Key::Tab);
    assert_eq!(calls.take(), ["tabbed 보고서 false", "tabbed 보고서 true"]);
    // ↓ goes from the field to 확인, which Enter presses with the name; ← goes to 취소, which
    // Space presses.
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["accepted 보고서"]);
    press(&window, Key::LeftArrow);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);
    // ↑ goes back to the field, the name all selected: what is typed replaces it.
    press(&window, Key::UpArrow);
    chord(&window, &["x"]);
    assert_eq!(calls.take(), ["edited x"]);
    // Letters type nothing on a button; Tab there hands the name over as in the field.
    press(&window, Key::DownArrow);
    chord(&window, &["y"]);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    assert_eq!(calls.take(), ["accepted x", "tabbed x false"]);

    // While a syllable is composed in the field, Tab and ↓ leave it alone: the syllable is not
    // in the name yet.
    press(&window, Key::UpArrow);
    press(&window, Key::RightArrow);
    compose(&window, "ㅅ");
    press(&window, Key::Tab);
    press(&window, Key::DownArrow);
    commit_composition(&window, "서");
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["edited x서", "accepted x서"]);

    // The next item's name: the window starts again with it, its stem selected.
    window.set_name_view(NameView {
        serial: 1,
        title: "이름 바꾸기".into(),
        initial: "다음.txt".into(),
        select_end: i32::try_from("다음".len()).expect("short"),
        warning: "".into(),
        ok_enabled: false,
    });
    slint::platform::update_timers_and_animations();
    chord(&window, &["z"]);
    assert_eq!(calls.take(), ["edited z.txt"]);
}

#[test]
fn the_notice_window_closes_from_the_keys_on_its_button() {
    i_slint_backend_testing::init_no_event_loop();
    let notice = ui_bridge::new_notice_window().expect("NoticeWindow builds");
    let closed = Rc::new(RefCell::new(0));
    let count = Rc::clone(&closed);
    notice.on_closed(move || *count.borrow_mut() += 1);
    notice.show().expect("the notice shows");
    let press = |key: &str| {
        notice
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        notice
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    // Space, Enter and Esc press 확인; Tab keeps the keys on it.
    press(" ");
    press(&special(Key::Tab));
    press(&special(Key::Return));
    press(&special(Key::Escape));
    assert_eq!(*closed.borrow(), 3);
}

fn preflight_view(has_blocked: bool) -> PreflightView {
    let lines: Vec<SharedString> = vec!["a.txt: 이름이 너무 깁니다".into()];
    PreflightView {
        serial: i32::from(has_blocked),
        title: "복사하기 전에 확인할 것이 있습니다".into(),
        lines: ModelRc::new(slint::VecModel::from(lines.clone())),
        head: ModelRc::new(slint::VecModel::from(lines)),
        has_blocked,
    }
}

#[test]
fn the_preflight_window_starts_on_cancel() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_preflight_answered(move |choice| record.note(format!("answer {choice}")));
    let show = |has_blocked: bool| {
        window.set_dialog(DialogKind::None);
        window.set_preflight_view(preflight_view(has_blocked));
        window.set_dialog(DialogKind::Preflight);
        slint::platform::update_timers_and_animations();
    };

    // Enter on 취소 (2); Tab goes to 막힌 항목 건너뛰기 (1), then 계속 (0), then round to 취소.
    show(true);
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(
        calls.take(),
        ["answer 2", "answer 1", "answer 0", "answer 2"]
    );
    // Without blocked items, Tab and Shift+Tab go between 취소 and 계속.
    show(false);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Return);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 0", "answer 2", "answer 0"]);
}

#[test]
fn the_conflict_window_reaches_its_box_and_buttons_by_tab() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_conflict_answered(move |choice, all| record.note(format!("answer {choice} {all}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_conflict_view(conflict_view());
    window.set_dialog(DialogKind::Conflict);
    slint::platform::update_timers_and_animations();
    let apply_all = || {
        labelled(
            &window,
            "남은 충돌에도 같은 선택 적용",
            AccessibleRole::Checkbox,
        )[0]
        .accessible_checked()
    };

    // ↑↑ chooses overwrite, which Enter alone does not confirm.
    press(&window, Key::UpArrow);
    press(&window, Key::UpArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    // Tab: the box, which Space flips; 작업 취소; the button, which confirms the overwrite.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(apply_all(), Some(true));
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 0 true"]);
    // Shift+Tab back to 작업 취소, which Space presses.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);

    // A new question starts again on the choices: Enter takes keeping both.
    window.set_conflict_view(ConflictView {
        serial: 2,
        ..conflict_view()
    });
    slint::platform::update_timers_and_animations();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["answer 2 false"]);
}

#[test]
fn the_picker_tabs_round_its_parts() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pick_filter_edited(move |text| record.note(format!("filter {text}")));
    let record = calls.clone();
    window.on_pick_path_edited(move |text| record.note(format!("path {text}")));
    let record = calls.clone();
    window.on_pick_new_folder(move || record.note("new folder"));
    let record = calls.clone();
    window.on_pick_mode(move |is_move| record.note(format!("move {is_move}")));
    let record = calls.clone();
    window.on_pick_policy(move |policy| record.note(format!("policy {policy}")));
    let record = calls.clone();
    window.on_pick_confirmed(move || record.note("confirmed"));
    let record = calls.clone();
    window.on_pick_enter(move || record.note("enter"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    slint::platform::update_timers_and_animations();

    // The filter has the keys; Tab goes to the path field, whose text is all selected: what is
    // typed replaces it.
    chord(&window, &["백"]);
    press(&window, Key::Tab);
    chord(&window, &["/"]);
    assert_eq!(calls.take(), ["filter 백", "path /"]);
    // 새 폴더, which Enter presses.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["new folder"]);
    // 이동/복사: → copies, ← moves.
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    press(&window, Key::LeftArrow);
    assert_eq!(calls.take(), ["move false", "move true"]);
    // 이름이 겹치면: → goes to 덮어쓰기; Enter there is the picker's Enter.
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["policy 1", "enter"]);
    // 취소, then the button: Space confirms (an overwrite too, since the button is pressed).
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["confirmed"]);
    // Round to the filter, whose text is all selected, and back with Shift+Tab to the button,
    // then 취소.
    press(&window, Key::Tab);
    chord(&window, &["업"]);
    assert_eq!(calls.take(), ["filter 업"]);
    press_shifted(&window, Key::Tab);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);

    // A button that is off is passed over: without 새 폴더, Tab goes from the path to 이동/복사.
    window.set_pick_view(PickView {
        can_make_folder: false,
        ..pick_view()
    });
    // From 취소: the button, the filter, the path, 이동/복사.
    for _ in 0..4 {
        press(&window, Key::Tab);
    }
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["move false"]);

    // The items of an archive are only copied: no 이동/복사, and Tab goes on to 이름이 겹치면.
    let toggle = || labelled(&window, "이동", AccessibleRole::RadioButton).len();
    assert_eq!(toggle(), 1);
    window.set_pick_view(PickView {
        is_move: false,
        can_move: false,
        ..pick_view()
    });
    assert_eq!(toggle(), 0);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["policy 1"]);
}

/// The place and the size of the pane called `label`; `None` while it does not show.
fn pane_box(window: &MainWindow, label: &str) -> Option<(LogicalPosition, LogicalSize)> {
    labelled(window, label, AccessibleRole::Groupbox)
        .first()
        .map(|pane| (pane.absolute_position(), pane.size()))
}

fn shown_pane(window: &MainWindow, label: &str) -> (LogicalPosition, LogicalSize) {
    pane_box(window, label).unwrap_or_else(|| panic!("the {label} shows"))
}

#[test]
fn the_divider_shares_the_room_and_a_double_click_evens_it() {
    let window = window();
    let shares = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&shares);
    window.on_split_changed(move |share| record.borrow_mut().push(share));
    let (left_at, left) = shown_pane(&window, "왼쪽 패널");
    let (right_at, right) = shown_pane(&window, "오른쪽 패널");
    assert!((left.width - right.width).abs() < 1.0, "even at the start");
    let gap = right_at.x - (left_at.x + left.width);
    let room = left.width + right.width;
    let middle_y = left_at.y + left.height / 2.0;
    let grip = LogicalPosition::new(left_at.x + left.width + gap / 2.0, middle_y);

    // Dragged to 30% of the room: the panes follow the pointer, and Rust is told at the
    // release.
    pointer(&window, "press", grip);
    let to = LogicalPosition::new(left_at.x + room * 0.3 + gap / 2.0, middle_y);
    for step in [1.0, 2.0, 3.0, 4.0] {
        let x = grip.x + (to.x - grip.x) * step / 4.0;
        pointer(&window, "move", LogicalPosition::new(x, middle_y));
    }
    let (_, dragged) = shown_pane(&window, "왼쪽 패널");
    assert!(
        (dragged.width - room * 0.3).abs() < 2.0,
        "{}",
        dragged.width
    );
    assert!(
        shares.borrow().is_empty(),
        "nothing is told before the release"
    );
    pointer(&window, "release", to);
    let told = shares.borrow().clone();
    assert_eq!(told.len(), 1);
    assert!((told[0] - 0.3).abs() < 0.01, "{told:?}");
    // Rust's share is the one shown after the release.
    window.set_split_share(told[0]);
    let (_, left) = shown_pane(&window, "왼쪽 패널");
    let (_, right) = shown_pane(&window, "오른쪽 패널");
    assert!((left.width / (left.width + right.width) - 0.3).abs() < 0.01);

    // Past the edge, the first pane keeps 200px (more than a tenth of this room).
    let grip = LogicalPosition::new(left_at.x + left.width + gap / 2.0, middle_y);
    pointer(&window, "press", grip);
    pointer(
        &window,
        "move",
        LogicalPosition::new(grip.x - 5.0, middle_y),
    );
    pointer(&window, "move", LogicalPosition::new(0.0, middle_y));
    pointer(&window, "release", LogicalPosition::new(0.0, middle_y));
    let last = *shares.borrow().last().expect("told");
    assert!((last * room - 200.0).abs() < 1.0, "{last} of {room}");

    // A double click asks for an even split.
    window.set_split_share(0.3);
    shares.borrow_mut().clear();
    pointer(&window, "move", grip);
    for _ in 0..2 {
        pointer(&window, "press", grip);
        pointer(&window, "release", grip);
    }
    assert_eq!(shares.borrow().as_slice(), [0.5]);
}

#[test]
fn panes_one_above_the_other_fit_the_smallest_window() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_stacked(true);
    let (top_at, top) = shown_pane(&window, "왼쪽 패널");
    let (bottom_at, bottom) = shown_pane(&window, "오른쪽 패널");
    assert!(
        bottom_at.y > top_at.y + top.height,
        "the right pane is below"
    );
    assert!((top_at.x - bottom_at.x).abs() < 1.0);
    assert!((top.width - bottom.width).abs() < 1.0);
    assert!((top.height - bottom.height).abs() < 1.0, "split evenly");
    // Each keeps room for its rows below its tab strip, path row and status bar (110px).
    assert!(top.height > 200.0, "{}", top.height);
    assert!(top.width > 500.0, "{}", top.width);
    assert!(bottom_at.y + bottom.height <= 560.0);
    // The divider lies between them, and a drag moves it up and down.
    let shares = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&shares);
    window.on_split_changed(move |share| record.borrow_mut().push(share));
    let gap = bottom_at.y - (top_at.y + top.height);
    let grip = LogicalPosition::new(
        top_at.x + top.width / 2.0,
        top_at.y + top.height + gap / 2.0,
    );
    drag_to(&window, grip, LogicalPosition::new(grip.x, grip.y + 40.0));
    pointer(
        &window,
        "release",
        LogicalPosition::new(grip.x, grip.y + 40.0),
    );
    let told = shares.borrow().clone();
    assert_eq!(told.len(), 1);
    assert!(told[0] > 0.5, "{told:?}");
}

#[test]
fn each_pane_keeps_200px_however_far_the_divider_goes() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_show_preview(true);
    let shares = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&shares);
    window.on_split_changed(move |share| record.borrow_mut().push(share));
    let (left_at, left) = shown_pane(&window, "왼쪽 패널");
    let (right_at, right) = shown_pane(&window, "오른쪽 패널");
    let room = left.width + right.width;
    let least = (room * 0.1).max(200.0_f32.min(room / 2.0));
    let middle_y = left_at.y + left.height / 2.0;
    let grip = LogicalPosition::new((left_at.x + left.width + right_at.x) / 2.0, middle_y);

    // Dragged to the window's left edge: the left pane keeps its least room.
    drag_to(&window, grip, LogicalPosition::new(0.0, middle_y));
    let (_, dragged) = shown_pane(&window, "왼쪽 패널");
    assert!(dragged.width >= least - 1.0, "{} of {room}", dragged.width);
    pointer(&window, "release", LogicalPosition::new(0.0, middle_y));
    // A share Rust keeps (from 10%) shows no narrower either, on both sides.
    for share in [0.1, 0.9] {
        window.set_split_share(share);
        let (_, left) = shown_pane(&window, "왼쪽 패널");
        let (_, right) = shown_pane(&window, "오른쪽 패널");
        assert!(
            left.width >= least - 1.0 && right.width >= least - 1.0,
            "{share}"
        );
    }
    assert_eq!(shares.borrow().len(), 1);
}

#[test]
fn one_pane_shows_only_the_active_one_with_the_whole_room() {
    let window = window();
    let (left_at, _) = shown_pane(&window, "왼쪽 패널");
    let (right_at, right) = shown_pane(&window, "오른쪽 패널");
    let whole = right_at.x + right.width - left_at.x;

    window.set_dual_pane(false);
    let (_, alone) = shown_pane(&window, "왼쪽 패널");
    assert!(pane_box(&window, "오른쪽 패널").is_none());
    assert!(
        (alone.width - whole).abs() < 1.0,
        "{} of {whole}",
        alone.width
    );

    // The right pane has the keyboard: it is the one that shows.
    window.set_right_pane(PaneView {
        active: true,
        ..PaneView::default()
    });
    assert!(pane_box(&window, "왼쪽 패널").is_none());
    let (at, alone) = shown_pane(&window, "오른쪽 패널");
    assert!((at.x - left_at.x).abs() < 1.0);
    assert!((alone.width - whole).abs() < 1.0);
}

#[test]
fn the_tree_and_the_preview_panel_come_and_go() {
    let window = window();
    let (wide_at, _) = shown_pane(&window, "왼쪽 패널");
    assert!(!labelled(&window, "폴더 트리", AccessibleRole::List).is_empty());
    assert!(pane_box(&window, "미리 보기").is_none());

    // Without the tree, the panes start where it was.
    window.set_show_tree(false);
    assert!(labelled(&window, "폴더 트리", AccessibleRole::List).is_empty());
    let (at, _) = shown_pane(&window, "왼쪽 패널");
    assert!(at.x < wide_at.x - 200.0, "{} and {}", at.x, wide_at.x);

    // The preview panel's place takes the right end.
    window.set_show_preview(true);
    let (preview_at, preview) = shown_pane(&window, "미리 보기");
    let (right_at, right) = shown_pane(&window, "오른쪽 패널");
    assert!(preview_at.x > right_at.x + right.width);
    assert!(preview.width >= 200.0);
    assert!(preview_at.x + preview.width <= 1280.0);
}

/// The 보기 menu and each of its sub-menus fit a 900x560 window in Korean and in English, whose
/// words are longer (I18N-01): with every item there is, every column and the largest look, each
/// menu is shorter than the window, and the menus that show side by side (a sub-menu beside its
/// menu) are narrower than it together, each inside it. At the default size the menu's last item
/// ends well before 500px below the menu's top in both. The app draws these menus on every
/// system (THEME-07), so this is where each system shows them.
#[test]
fn the_view_menu_fits_the_smallest_window_in_both_languages() {
    let window = window();
    let mut pane = listed_pane(vec![entry("a.txt", EntryKind::File, 10)]);
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL.into_iter().map(ShownColumn::new).collect(),
        ..FolderView::default()
    });
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    window.set_system_menu_offered(true);
    window.set_removal_offer(2);
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        let say = |key: &str| words.text(key, &[]);
        window.window().set_size(LogicalSize::new(1280.0, 800.0));
        window.set_density(1);
        window.set_font_scale(100);
        slint::platform::update_timers_and_animations();
        let button = labelled(&window, &say("toolbar-view"), AccessibleRole::Button).remove(0);
        let open = |subs: &[&str]| {
            button.invoke_accessible_default_action();
            for sub in subs {
                choose_item(&window, &say(sub));
            }
        };
        open(&[]);
        let end = menu_item_depth(&window, &say("view-settings"));
        assert!(
            end < 490.0,
            "{lang:?}: the menu is {end}px tall to its last item"
        );
        press(&window, Key::Escape);

        window.window().set_size(LogicalSize::new(900.0, 560.0));
        window.set_density(2);
        window.set_font_scale(130);
        slint::platform::update_timers_and_animations();
        let fits =
            |shown: &str, count: usize| menus_fit(&window, &format!("{lang:?} {shown}"), count);
        // At this look the menu scrolls in this window: the keys reach the sub-menus.
        let open = |subs: &[&str]| {
            button.invoke_accessible_default_action();
            for sub in subs {
                key_to_item(&window, &say(sub));
                press(&window, Key::RightArrow);
            }
        };
        open(&[]);
        fits("view", 1);
        press(&window, Key::Escape);
        for sub in [
            "view-mode",
            "view-sort",
            "view-columns",
            "view-theme",
            "tree-title",
            "view-job-panel",
            "view-layout",
            "view-tab",
            "command-copy-path",
            "view-settings",
        ] {
            open(&[sub]);
            fits(sub, 2);
            for _ in 0..2 {
                press(&window, Key::Escape);
            }
        }
        for (sub, then) in [
            ("view-sort", "view-then-sort"),
            ("view-columns", "view-column-order"),
            ("tree-title", "sidebar-collections"),
            ("view-settings", "view-open-in"),
        ] {
            open(&[sub, then]);
            fits(then, 3);
            for _ in 0..3 {
                press(&window, Key::Escape);
            }
        }
    }
}

/// `count` panels of the menu the app draws show (`shown` says which) in the 900x560 window:
/// each inside it, all of them narrower than it together and each shorter than it.
fn menus_fit(window: &MainWindow, shown: &str, count: usize) {
    let panels = menu_panels(window);
    let sizes: Vec<LogicalSize> = panels.iter().map(ElementHandle::size).collect();
    assert_eq!(sizes.len(), count, "{shown}: the menus that show");
    // The app draws them where they show: each inside the window.
    for panel in &panels {
        let (at, size) = (panel.absolute_position(), panel.size());
        assert!(
            at.x >= 0.0 && at.y >= 0.0 && at.x + size.width <= 900.0 && at.y + size.height <= 560.0,
            "{shown}: a menu at {at:?}, {size:?}"
        );
    }
    let wide: f32 = sizes.iter().map(|size| size.width).sum();
    assert!(
        wide <= 900.0,
        "{shown}: the menus side by side are {wide}px wide: {sizes:?}"
    );
    for size in &sizes {
        assert!(
            size.height <= 560.0,
            "{shown}: a menu {}px tall",
            size.height
        );
    }
}

/// Each of `row`, in this order, starts where the one before it ends or after, and all of them
/// lie inside `frame` with `pad` to spare at its sides: the words of a row of a dialog show
/// whole, side by side.
fn lies_in_a_row(frame: &ElementHandle, row: &[ElementHandle], pad: f32, what: &str) {
    let left = |element: &ElementHandle| element.absolute_position().x;
    let right = |element: &ElementHandle| left(element) + element.size().width;
    let named = |element: &ElementHandle| element.accessible_label().unwrap_or_default();
    let first = row.first().expect("a row");
    let last = row.last().expect("a row");
    assert!(
        left(first) >= left(frame) + pad - 0.5 && right(last) <= right(frame) - pad + 0.5,
        "{what}: {:?} to {:?} is {}..{}, the dialog {}..{}",
        named(first),
        named(last),
        left(first),
        right(last),
        left(frame),
        right(frame)
    );
    for pair in row.windows(2) {
        assert!(
            right(&pair[0]) <= left(&pair[1]) + 0.5,
            "{what}: {:?} runs into {:?}",
            named(&pair[0]),
            named(&pair[1])
        );
    }
}

/// The search window (FIND-02) in `lang`, at the size and the look the window has: every row of it
/// lies in it side by side, and it lies in the window whole, with a long reason under the fields.
fn the_search_window_holds_its_words(window: &MainWindow, words: &Localizer, lang: Lang) {
    let say = |key: &str| words.text(key, &[]);
    let one = |label: &str, role| {
        labelled(window, label, role)
            .pop()
            .unwrap_or_else(|| panic!("{lang:?}: no {label:?}"))
    };
    window.set_search_view(SearchView {
        problem: words.text("search-wrong-depth", &[]).into(),
        warns: true,
        place: words
            .text(
                "search-place",
                &[("folder", "아주 긴 이름의 폴더 ".repeat(20).into())],
            )
            .into(),
        has_system: true,
        // As long a name as a label can have.
        label: 2,
        label_name: "아주 긴 이름의 라벨 ".repeat(3).into(),
        label_color: 1,
        ..view_with_offers("", 0, &["아주 긴 이름의 태그 ".repeat(5).as_str(); 5], 0)
    });
    window.set_dialog(DialogKind::Search);
    slint::platform::update_timers_and_animations();
    let frame = one(&say("search-window"), AccessibleRole::Groupbox);
    let (at, size) = (frame.absolute_position(), frame.size());
    assert!(
        at.y >= 0.0 && at.y + size.height <= 560.0,
        "{lang:?}: the search window is {}px tall",
        size.height
    );
    let radio = |key: &str| one(&say(key), AccessibleRole::RadioButton);
    let field = |key: &str| one(&say(key), AccessibleRole::TextInput);
    let boxed = |key: &str| one(&say(key), AccessibleRole::Checkbox);
    let kinds = [
        "all",
        "files",
        "folders",
        "documents",
        "pictures",
        "videos",
        "audio",
        "archives",
    ];
    let label = one(&say("column-label"), AccessibleRole::Combobox);
    let rows: [Vec<ElementHandle>; 7] = [
        vec![label, field("column-tags")],
        vec![
            field("search-name"),
            radio("pattern-wildcards"),
            radio("filter-text"),
            radio("pattern-regex"),
        ],
        vec![boxed("search-content-regex"), boxed("search-match-case")],
        kinds
            .map(|kind| radio(&format!("search-kind-{kind}")))
            .into(),
        vec![
            radio("search-by-modified"),
            radio("search-by-created"),
            field("search-from"),
            field("search-until"),
        ],
        // The longest row of them, as on Windows, which has the attribute 시스템.
        vec![
            boxed("search-readonly"),
            boxed("search-hidden"),
            boxed("search-system"),
        ],
        vec![field("search-depth"), field("search-excluded")],
    ];
    for (number, row) in rows.iter().enumerate() {
        lies_in_a_row(&frame, row, 20.0, &format!("{lang:?} search {number}"));
    }
    // What a field needs for a few words stays for the tags beside the longest name.
    let tags = field("column-tags");
    assert!(tags.size().width >= 150.0, "{lang:?}: {:?}", tags.size());
    // The tags that are offered lie in it too, over what is below their field.
    tags.mock_single_click(slint::platform::PointerEventButton::Left);
    slint::platform::update_timers_and_animations();
    let list = one(&say("tags-used"), AccessibleRole::List);
    let (from, under) = (tags.absolute_position(), list.absolute_position());
    assert!(
        under.y >= from.y + tags.size().height,
        "{lang:?}: below the field"
    );
    assert!(
        under.y + list.size().height <= at.y + size.height,
        "{lang:?}: the offers end at {}, the window at {}",
        under.y + list.size().height,
        at.y + size.height
    );
}

/// A coarse guard, which sees a row that grows past its dialog by far and no small overflow: the
/// words of the dialogs in English (I18N-01), longer than the Korean ones, lie in the smallest
/// window at the largest look (THEME-07): the choices of the pattern window, the foot
/// of the conflict window with the items left, the picker's conflict policy and the buttons of
/// the properties window lie inside their dialogs, side by side; in Korean too. The rule is
/// checked, no width. The testing backend shapes the words with the fonts of the machine it runs
/// on (Slint 1.18.1, as no test font is set): here Inter, and `WenQuanYi Zen Hei` for Hangul, a
/// full em a syllable; another machine's fonts measure otherwise. So it catches a row that grows
/// past its dialog by far, not one a few pixels over (Inter's 130 % under Xvfb once ran "Regular
/// Expression" past the pattern window, which this did not see); screenshots under Xvfb look at
/// the rest (docs/i18n.md).
#[test]
fn the_dialogs_hold_their_words_in_both_languages_at_the_largest_look() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    show_look(&window, 2, 130);
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        let say = |key: &str| words.text(key, &[]);
        let one = |label: &str, role| {
            labelled(&window, label, role)
                .pop()
                .unwrap_or_else(|| panic!("{lang:?}: no {label:?}"))
        };
        let show = |kind| {
            window.set_dialog(kind);
            slint::platform::update_timers_and_animations();
        };

        window.set_pattern_view(pattern_view("", "", true));
        show(DialogKind::Pattern);
        let frame = one(&say("pattern-title"), AccessibleRole::Groupbox);
        let row = [
            one(&say("pattern-wildcards"), AccessibleRole::RadioButton),
            one(&say("pattern-regex"), AccessibleRole::RadioButton),
            one(&say("pattern-ignore-case"), AccessibleRole::Checkbox),
        ];
        lies_in_a_row(&frame, &row, 24.0, &format!("{lang:?} pattern"));
        let row = [
            one(&say("pattern-replace"), AccessibleRole::RadioButton),
            one(&say("pattern-add"), AccessibleRole::RadioButton),
        ];
        lies_in_a_row(&frame, &row, 24.0, &format!("{lang:?} pattern mode"));
        show(DialogKind::None);

        the_search_window_holds_its_words(&window, &words, lang);
        show(DialogKind::None);

        let items_left = words.text("job-items-left", &[("count", rf_ui::i18n::count(12))]);
        window.set_conflict_view(ConflictView {
            items_left: items_left.clone().into(),
            ..conflict_view()
        });
        show(DialogKind::Conflict);
        let frame = one("같은 이름의 파일이 이미 있습니다", AccessibleRole::Groupbox);
        let row = [
            one(&say("conflict-apply-all"), AccessibleRole::Checkbox),
            one(&items_left, AccessibleRole::Text),
            one(&say("conflict-cancel-job"), AccessibleRole::Button),
            one(&say("common-continue"), AccessibleRole::Button),
        ];
        lies_in_a_row(&frame, &row, 28.0, &format!("{lang:?} conflict"));
        show(DialogKind::None);

        window.set_pick_view(pick_view());
        show(DialogKind::Pick);
        let frame = one("어디로 이동할까요?", AccessibleRole::Groupbox);
        let mut row = vec![one(&say("pick-on-conflict"), AccessibleRole::RadioGroup)];
        row.extend(
            [
                "pick-choice-ask",
                "policy-overwrite",
                "policy-skip",
                "pick-choice-rename",
                "policy-if-newer",
                "policy-if-size-differs",
            ]
            .map(|key| one(&say(key), AccessibleRole::RadioButton)),
        );
        // The track, then its segments inside it, in order.
        lies_in_a_row(&frame, &row[..1], 24.0, &format!("{lang:?} picker"));
        lies_in_a_row(
            &row[0],
            &row[1..],
            0.0,
            &format!("{lang:?} picker's policies"),
        );
        show(DialogKind::None);

        window.set_properties_view(PropertiesView {
            system: true,
            ..properties_view(false, -1)
        });
        show(DialogKind::Properties);
        let frame = one(&say("properties-window"), AccessibleRole::Groupbox);
        let row = [
            one(&say("command-system-properties"), AccessibleRole::Button),
            one(&say("common-close"), AccessibleRole::Button),
        ];
        lies_in_a_row(&frame, &row, 20.0, &format!("{lang:?} properties"));
        show(DialogKind::None);
    }
}

/// The default layout, as Rust sets it back after a checkable item of the 보기 menu flipped
/// its own mark.
fn default_layout(window: &MainWindow) {
    window.set_show_toolbar(true);
    window.set_show_tree(true);
    window.set_tree_per_pane(false);
    window.set_show_preview(false);
    window.set_dual_pane(true);
    window.set_stacked(false);
    window.set_sync_navigation(false);
    window.set_jobs_window(false);
}

#[test]
fn the_view_menu_switches_the_layout() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let record = calls.clone();
    window.on_split_changed(move |share| record.note(format!("split {share:.2}")));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    // The menu opens, and the sub-menu `sub` of it ("" for none).
    let open = |sub: &str| {
        button.invoke_accessible_default_action();
        if !sub.is_empty() {
            choose_item(&window, sub);
        }
    };
    let choose = |sub: &str, item: &str| {
        open(sub);
        choose_item(&window, item);
        default_layout(&window);
    };
    for (sub, item, call) in [
        ("", "툴바", "toggle-toolbar"),
        ("폴더 트리", "공유 트리", "tree-shared"),
        ("폴더 트리", "패널별 트리", "tree-per-pane"),
        ("폴더 트리", "트리 숨김", "tree-hidden"),
        ("폴더 트리", "폴더 트리로 가기", "focus-tree"),
        ("", "미리 보기 패널", "toggle-preview"),
        ("배치", "듀얼 패널", "toggle-dual"),
        ("배치", "위아래로 나누기", "toggle-split"),
        ("배치", "두 패널을 같은 크기로", "split 0.50"),
        ("배치", "분할선을 왼쪽으로", "split 0.40"),
        ("배치", "분할선을 오른쪽으로", "split 0.60"),
        ("배치", "패널 바꾸기", "swap-panes"),
        ("배치", "같은 폴더를 반대편에", "same-folder"),
        ("배치", "탐색 동기화", "toggle-sync"),
    ] {
        choose(sub, item);
        assert_eq!(calls.take(), [call], "{item}");
    }
    // The menu fits a window 560px tall below its button (about 45px down), with room to spare:
    // its last item ends well before 500px of the menu (the testing backend tells the places of
    // a menu's items in the menu).
    open("");
    let end = menu_item_depth(&window, "설정");
    assert!(
        end < 490.0,
        "the 보기 menu is {end}px tall to its last item"
    );
    press(&window, Key::Escape);
    // One above the other, the divider goes up and down.
    window.set_stacked(true);
    open("배치");
    for item in ["분할선을 위로", "분할선을 아래로"] {
        assert!(
            ElementHandle::find_by_accessible_label(&window, item)
                .next()
                .is_some(),
            "{item}"
        );
    }
    choose("테마", "밝게");
    calls.take();
    // With one pane, the items for the divider and the other pane do nothing.
    for (sub, item) in [
        ("배치", "두 패널을 같은 크기로"),
        ("배치", "분할선을 왼쪽으로"),
        ("배치", "같은 폴더를 반대편에"),
        ("배치", "탐색 동기화"),
    ] {
        window.set_dual_pane(false);
        open(sub);
        choose_item(&window, item);
        assert_eq!(calls.take(), Vec::<String>::new(), "{item}");
        // A disabled item leaves the menu open: Esc closes it (and the sub-menu first).
        press(&window, Key::Escape);
        if !sub.is_empty() {
            press(&window, Key::Escape);
        }
    }
    default_layout(&window);
    // The marks show the layout as Rust sets it back after each toggle: 툴바 and 미리 보기
    // 패널 in the menu, 듀얼 패널, 위아래로 나누기 and 탐색 동기화 in its 배치 menu (and no
    // other: the extensions are not shown; the tree's are in its own menu, below).
    window.set_show_extensions(false);
    let marks = || {
        open("배치");
        menu_marks(&window)
    };
    for (tree, preview, dual, stacked, sync, count) in [
        (true, false, true, false, false, 2),
        (false, false, false, false, false, 1),
        (true, true, true, true, true, 5),
    ] {
        window.set_show_tree(tree);
        window.set_show_preview(preview);
        window.set_dual_pane(dual);
        window.set_stacked(stacked);
        window.set_sync_navigation(sync);
        assert_eq!(marks(), count, "{count} of the layout");
        press(&window, Key::Escape);
        press(&window, Key::Escape);
    }
}

#[test]
fn the_view_menu_s_folder_tree_menu_marks_the_mode_the_window_has() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = |sub: &str| {
        button.invoke_accessible_default_action();
        choose_item(&window, sub);
    };
    // 폴더 트리 ▸ marks the one mode the window has: shared, each pane's own, or hidden; and
    // only a tree that shows can be gone to.
    let marked = |item: &str| menu_marked(&window, item);
    for (shown, per_pane, mode) in [
        (true, false, "공유 트리"),
        (true, true, "패널별 트리"),
        (false, false, "트리 숨김"),
        (false, true, "트리 숨김"),
    ] {
        window.set_show_tree(shown);
        window.set_tree_per_pane(per_pane);
        open("폴더 트리");
        for item in ["공유 트리", "패널별 트리", "트리 숨김"] {
            assert_eq!(marked(item), item == mode, "{item} for {mode}");
        }
        // Choosing it again keeps it the only mark.
        choose_item(&window, mode);
        open("폴더 트리");
        assert!(marked(mode), "{mode} again");
        if !shown {
            choose_item(&window, "폴더 트리로 가기");
            assert!(!calls.take().contains(&"focus-tree".to_owned()));
            press(&window, Key::Escape);
        }
        press(&window, Key::Escape);
        press(&window, Key::Escape);
        calls.take();
    }
    // The tree's own menu shows the key of 트리 숨김 (KEY-03), at the item's right.
    ui_bridge::show_shortcuts(&window, Os::Windows);
    open("폴더 트리");
    assert!(menu_rows(&window).iter().any(|row| {
        row.accessible_label().as_deref() == Some("트리 숨김")
            && row.accessible_description().as_deref() == Some("Ctrl+B")
    }));
    press(&window, Key::Escape);
    press(&window, Key::Escape);
}

#[test]
fn the_view_menu_puts_the_job_panel_in_a_window_of_its_own() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = || {
        button.invoke_accessible_default_action();
        choose_item(&window, "작업 패널");
    };
    // 작업 패널 ▸ 별도 창 (LAY-09) asks Rust, which keeps the choice.
    open();
    choose_item(&window, "별도 창");
    assert_eq!(calls.take(), ["toggle-jobs-window"]);
    // Its mark shows while the panel is in its own window, as Rust sets it (with the marks of
    // 폴더 트리 and 파일 확장자 보기 in the menu behind it).
    for (in_window, marks) in [(false, 2), (true, 3)] {
        window.set_jobs_window(in_window);
        open();
        assert_eq!(menu_marks(&window), marks, "별도 창 {in_window}");
        press(&window, Key::Escape);
        press(&window, Key::Escape);
    }
    // With the keys: the tenth item of the menu, after 미리 보기 패널; → opens it, ↓ and Enter
    // take its one item.
    window.set_jobs_window(false);
    window.invoke_show_view_menu();
    for _ in 0..10 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::RightArrow);
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["toggle-jobs-window"]);
}

#[test]
fn the_view_menu_s_settings_choose_what_a_drop_does() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let record = calls.clone();
    window.on_drag_default_chosen(move |choice| record.note(format!("drag-default {choice}")));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    // The menu opens, and the sub-menus `subs` of it in turn.
    let open = |subs: &[&str]| {
        button.invoke_accessible_default_action();
        for sub in subs {
            choose_item(&window, sub);
        }
    };
    // The four defaults are items of 설정 ▸ 끌어 놓기.
    let items = [(0, "이동"), (1, "복사"), (2, "OS 방식"), (3, "매번 묻기")];
    for (choice, item) in items {
        open(&["설정", "끌어 놓기"]);
        choose_item(&window, item);
        assert_eq!(calls.take(), [format!("drag-default {choice}")], "{item}");
    }
    // The default Rust sets has the one mark of the sub-menus, beside the 툴바's in the menu behind it
    // (the others' marks are off).
    window.set_show_tree(false);
    window.set_dual_pane(false);
    window.set_show_extensions(false);
    window.set_move_undo_toast(false);
    window.set_show_thumbnails(false);
    window.set_system_icons(false);
    window.set_mark_split_names(false);
    window.set_long_press(false);
    window.set_long_press_ms(0);
    let marked_by = |item: &str| menu_marked(&window, item);
    for (choice, item) in items {
        window.set_drag_default(choice);
        open(&["설정", "끌어 놓기"]);
        let marks = menu_marks(&window);
        assert_eq!(marks, 2, "{item}");
        assert!(marked_by(item), "the mark is by {item}");
        for _ in 0..3 {
            press(&window, Key::Escape);
        }
    }
    // The switch of the undo toast has its mark while it is on.
    window.set_move_undo_toast(true);
    open(&["설정", "끌어 놓기"]);
    assert_eq!(menu_marks(&window), 3);
    assert!(marked_by("끌어서 옮긴 뒤 되돌리기 알림"));
    choose_item(&window, "끌어서 옮긴 뒤 되돌리기 알림");
    assert_eq!(calls.take(), ["toggle-move-undo-toast"]);
    // The switches say their commands. The right click's Windows menu is offered on Windows
    // alone.
    let windows_menu = "오른쪽 클릭에 Windows 메뉴 바로 띄우기";
    open(&["설정"]);
    assert!(
        ElementHandle::find_by_accessible_label(&window, windows_menu)
            .next()
            .is_none()
    );
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    // So does the thumbnails' switch (VIEW-09), marked while it is on.
    window.set_move_undo_toast(false);
    window.set_show_thumbnails(true);
    open(&["설정"]);
    assert!(marked_by("썸네일 보이기"));
    choose_item(&window, "썸네일 보이기");
    assert_eq!(calls.take(), ["toggle-thumbnails"]);
    // And that of the system's icons (THEME-08).
    window.set_show_thumbnails(false);
    window.set_system_icons(true);
    open(&["설정"]);
    assert!(marked_by("시스템 아이콘 보이기"));
    choose_item(&window, "시스템 아이콘 보이기");
    assert_eq!(calls.take(), ["toggle-system-icons"]);
    window.set_system_icons(false);
    // The checkbox mode is an item of 설정 too, which the keys reach (KEY-02): marked while it
    // is on, and the same command as the 선택 menu's.
    window.set_checkbox_select(false);
    open(&["설정"]);
    assert!(!marked_by("체크박스로 선택"));
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    window.set_checkbox_select(true);
    open(&["설정"]);
    assert!(marked_by("체크박스로 선택"));
    choose_item(&window, "체크박스로 선택");
    assert_eq!(calls.take(), ["toggle-checkboxes"]);
    window.set_system_menu_offered(true);
    // With every item there is (the Windows one too), the sub-menu still ends inside a 900x560
    // window.
    // (Taller than the window, a panel scrolls: the keys bring an item into view.)
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    open(&["설정"]);
    press(&window, Key::End);
    let end = menu_item_end(&window, windows_menu);
    assert!(end <= 560.0, "설정 ends at {end}px of 560");
    choose_item(&window, windows_menu);
    assert_eq!(calls.take(), ["toggle-system-menu-first"]);
}

/// 보기 ▸ 설정 ▸ 밖에서 연 폴더 (WINX-05) is one row of 설정 on every system, with its three
/// places beside it: each asks Rust for its number, the one Rust sets has the mark, and the keys
/// reach them (KEY-02).
#[test]
fn the_view_menu_s_settings_choose_where_a_folder_from_outside_opens() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_open_in_chosen(move |choice| record.note(format!("open-in {choice}")));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = |subs: &[&str]| {
        button.invoke_accessible_default_action();
        for sub in subs {
            choose_item(&window, sub);
        }
    };
    let close = |levels: usize| {
        for _ in 0..levels {
            press(&window, Key::Escape);
        }
    };
    let items = [(0, "새 탭"), (1, "새 창"), (2, "활성 패널")];
    for (choice, item) in items {
        open(&["설정", "밖에서 연 폴더"]);
        choose_item(&window, item);
        assert_eq!(calls.take(), [format!("open-in {choice}")], "{item}");
    }
    for (choice, item) in items {
        window.set_open_in(choice);
        open(&["설정", "밖에서 연 폴더"]);
        assert!(menu_marked(&window, item), "the mark is by {item}");
        for (_, other) in items.iter().filter(|(other, _)| *other != choice) {
            assert!(!menu_marked(&window, other), "no mark by {other}");
        }
        close(3);
    }
    // The keys: the row of 설정, → opens its places, ↓ ↓ and Enter take the second.
    open(&["설정"]);
    key_to_item(&window, "밖에서 연 폴더");
    press(&window, Key::RightArrow);
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["open-in 1"]);
}

#[test]
fn the_view_menu_s_settings_choose_whether_a_transfer_asks_about_each_failure() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = || {
        button.invoke_accessible_default_action();
        choose_item(&window, "설정");
        choose_item(&window, "복사와 이동");
    };
    let close = || {
        for _ in 0..3 {
            press(&window, Key::Escape);
        }
    };
    let ask = "복사·이동 오류는 파일마다 묻기";
    let marked = || menu_marked(&window, ask);
    // Off at first (XFER-09: a transfer carries on and lists its failures at the end): the item
    // has no mark, and says its command.
    open();
    assert!(!marked());
    choose_item(&window, ask);
    assert_eq!(calls.take(), ["toggle-ask-on-error"]);
    // The mark is Rust's to set: on while a transfer asks, off again when it does not.
    window.set_ask_on_error(true);
    open();
    assert!(marked());
    close();
    window.set_ask_on_error(false);
    open();
    assert!(!marked());
    close();
    // The keys reach it (KEY-02): F10 opens the menu, as its test shows; here the item is in
    // the sub-menu the keys walk, inside the smallest window with every other item there is.
    // At 보통 and 100 % an installed Windows build's 설정 is taller than the window has room for
    // (the tokens alone tell:
    // `state::tests::menu::settings_stays_inside_the_smallest_window_at_normal_density`): the
    // panel scrolls each item the keys reach into view.
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_system_menu_offered(true);
    window.set_removal_offer(2);
    button.invoke_accessible_default_action();
    choose_item(&window, "설정");
    key_to_item(&window, "복사와 이동");
    press(&window, Key::RightArrow);
    key_to_item(&window, ask);
    let end = menu_item_end(&window, ask);
    assert!(end <= 560.0, "the item ends at {end}px of 560");
    press(&window, Key::LeftArrow);
    press(&window, Key::End);
    let end = menu_item_end(&window, "제거 프로그램 열기");
    assert!(end <= 560.0, "설정 ends at {end}px of 560");
}

#[test]
fn the_view_menu_s_settings_end_with_the_way_to_remove_the_app() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = |subs: &[&str]| {
        button.invoke_accessible_default_action();
        for sub in subs {
            choose_item(&window, sub);
        }
    };
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let windows_menu = "오른쪽 클릭에 Windows 메뉴 바로 띄우기";

    // The way to remove the app is the last thing in 설정, where the system offers one (INST-05).
    let delete_title = format!("{} 완전 삭제…", rf_core::identity::DISPLAY_NAME);
    let delete = delete_title.as_str();
    let uninstall = "제거 프로그램 열기";
    let shown = |title: &str| {
        ElementHandle::find_by_accessible_label(&window, title)
            .next()
            .is_some()
    };
    // Not offered (Linux, a portable app): neither item shows.
    window.set_removal_offer(0);
    open(&["설정"]);
    assert!(!shown(delete) && !shown(uninstall));
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    // Windows, installed: 제거 프로그램 열기 under the Windows menu's item. With 밖에서 연 폴더
    // too (WINX-05) 설정 is taller than a 900x560 window has room for: the keys bring the last
    // item into view, inside the window (the keys reach a menu the pointer opened, before it
    // chooses anything).
    window.set_removal_offer(2);
    window.set_system_menu_offered(true);
    open(&["설정"]);
    assert!(shown(uninstall) && !shown(delete));
    press(&window, Key::End);
    let end = menu_item_end(&window, uninstall);
    assert!(end <= 560.0, "설정 ends at {end}px of 560");
    let at = |title: &str| {
        menu_item(&window, title)
            .unwrap_or_else(|| panic!("the menu shows {title}"))
            .absolute_position()
            .y
    };
    assert!(at(uninstall) > at(windows_menu));
    choose_item(&window, uninstall);
    assert_eq!(calls.take(), ["open-uninstaller"]);
    // macOS: 완전 삭제…, below everything else, inside the window.
    window.set_removal_offer(1);
    window.set_remove_app_title(delete.into());
    window.set_system_menu_offered(false);
    open(&["설정"]);
    assert!(shown(delete) && !shown(uninstall));
    assert!(at(delete) > at("썸네일 보이기"));
    let end = menu_item_end(&window, delete);
    assert!(end <= 560.0, "설정 ends at {end}px of 560");
    choose_item(&window, delete);
    assert_eq!(calls.take(), ["remove-app"]);
}

#[test]
fn the_tree_takes_the_keys_until_it_gives_them_back() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    // The tree uses ↓ (as its arrows and Esc); F12 is the window's.
    let down = special(Key::DownArrow);
    window.on_tree_key(move |_, text, _, _, _, _| {
        let used = text == down.as_str();
        record.note(if used { "tree ↓" } else { "tree other" });
        used
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);

    window.invoke_focus_tree(0);
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["tree ↓"]);
    // A key the tree does not use goes on to the window's keys.
    press(&window, Key::F12);
    assert_eq!(calls.take(), ["tree other", "key"]);

    // Back with the panes, the keys are theirs.
    window.invoke_focus_panes();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

/// One running job's row of the job panel.
fn job_row(title: &str) -> JobRowView {
    JobRowView {
        title: title.into(),
        detail: "assets → 백업".into(),
        progress: 0.25,
        progress_text: "3 / 12 항목".into(),
        ..JobRowView::default()
    }
}

/// A row of a job that waits in the queue, which can go up, down, or both.
fn waiting_row(detail: &str, can_up: bool, can_down: bool) -> JobRowView {
    JobRowView {
        title: "대기 중".into(),
        detail: detail.into(),
        can_up,
        can_down,
        ..JobRowView::default()
    }
}

/// The elements of `window`, the main window or the job panel's own, whose accessible label is
/// `label` and whose role is `role`.
fn labelled_in(window: &impl ElementRoot, label: &str, role: AccessibleRole) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(window, label)
        .filter(|element| element.accessible_role() == Some(role))
        .collect()
}

#[test]
fn a_running_job_shows_the_file_it_works_on_and_the_graph_of_its_speed() {
    let window = window();
    let graphs = || labelled(&window, "속도 그래프", AccessibleRole::Image);
    let top_of = |label: &str| {
        labelled(&window, label, AccessibleRole::Text)
            .remove(0)
            .absolute_position()
            .y
    };
    let rows = Rc::new(slint::VecModel::from(vec![
        JobRowView {
            current: "보고서-2026-최종.pdf".into(),
            ..job_row("복사 중")
        },
        job_row("이름 바꾸는 중"),
    ]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    // The line of the file the job works on now, under its progress line and above the next
    // job's row.
    assert_eq!(
        labelled(&window, "보고서-2026-최종.pdf", AccessibleRole::Text).len(),
        1
    );
    let file = top_of("보고서-2026-최종.pdf");
    let next = top_of("이름 바꾸는 중");
    let progress = labelled(&window, "3 / 12 항목", AccessibleRole::Text);
    assert_eq!(progress.len(), 2);
    assert!(progress[0].absolute_position().y < file && file < next);
    // A job that moves no bytes has no graph.
    assert!(graphs().is_empty());
    // One that does has its box from the first, and its line once there are two samples.
    let first = |change: &dyn Fn(JobRowView) -> JobRowView| {
        rows.set_row_data(0, change(rows.row_data(0).expect("a row")));
    };
    first(&|row| JobRowView {
        graphed: true,
        ..row
    });
    let graph = graphs();
    assert_eq!(graph.len(), 1);
    // The box on screen is the box the panel says the line has (`JobGraph`), a pixel a unit,
    // with the room around it: the one size, which Rust makes the line's points for.
    let (width, height) = ui_bridge::graph_box(&window);
    assert!(width > 0.0 && height > 0.0, "{width} {height}");
    let said = window.global::<JobGraph<'_>>();
    let wanted = (
        width + 2.0 * said.get_pad_x(),
        height + 2.0 * said.get_pad_y(),
    );
    let size = graph[0].size();
    assert!(
        (size.width - wanted.0).abs() < 0.5 && (size.height - wanted.1).abs() < 0.5,
        "{size:?} for {wanted:?}"
    );
    // A minute of samples that rise: the line Rust makes spans that box from corner to corner.
    let minute = rf_ui::jobs::JobRow {
        id: rf_jobs::JobId(1),
        title: "복사 중".to_owned(),
        detail: "assets → 백업".to_owned(),
        fraction: 0.25,
        progress: "3 / 12 항목".to_owned(),
        paused: false,
        waiting: false,
        current: "보고서-2026-최종.pdf".to_owned(),
        speeds: Some((0..60).collect()),
        queued: None,
    };
    let line = ui_bridge::job_row_view(&minute, (width, height)).graph;
    assert!(line.starts_with(&format!("M0.0 {height:.1} L")), "{line}");
    assert!(line.ends_with(&format!(" L{width:.1} 0.0")), "{line}");
    first(&|row| JobRowView {
        graph: line.clone(),
        ..row
    });
    assert_eq!(graphs().len(), 1);
    assert!(
        (top_of("이름 바꾸는 중") - next).abs() < 0.5,
        "the graph is as tall as the row"
    );
    // The file changes, and between two files there is none: the row keeps its height.
    for name in ["다음-파일.txt", ""] {
        first(&|row| JobRowView {
            current: name.into(),
            ..row
        });
        assert!((top_of("이름 바꾸는 중") - next).abs() < 0.5, "{name:?}");
    }
    assert!(labelled(&window, "다음-파일.txt", AccessibleRole::Text).is_empty());
}

#[test]
fn the_buttons_that_move_a_job_show_their_keys_in_both_windows() {
    let window = window();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    own.show().expect("the window shows");
    // One job runs and two wait, in the panel under the panes and in the panel's own window.
    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    let queue = Rc::new(slint::VecModel::from(vec![
        waiting_row("복사 · a → 백업", false, true),
        waiting_row("이동 · b → 백업", true, false),
    ]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    window.set_job_queue(ModelRc::from(Rc::clone(&queue)));
    own.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    own.set_job_queue(ModelRc::from(Rc::clone(&queue)));
    // The keys the buttons named `label` say, under the panes and in the window of its own.
    let keys_of = |buttons: Vec<ElementHandle>| -> Vec<String> {
        buttons
            .iter()
            .map(|button| button.accessible_description().unwrap_or_default().into())
            .collect()
    };
    let said = |label: &str| {
        (
            keys_of(labelled(&window, label, AccessibleRole::Button)),
            keys_of(labelled_in(&own, label, AccessibleRole::Button)),
        )
    };
    // Each window has its own keys to show: none until it is given them.
    let both = |keys: &str| (vec![keys.to_owned(); 2], vec![keys.to_owned(); 2]);
    assert_eq!(said("작업 순서 위로"), both(""));
    ui_bridge::show_shortcuts(&window, Os::Windows);
    assert_eq!(
        said("작업 순서 위로"),
        (vec!["Ctrl+Shift+↑".to_owned(); 2], vec![String::new(); 2]),
        "the main window's keys are not the other window's"
    );
    // As each system writes them, on the buttons of every row that waits, in both places; a
    // button that is off (the first row's 위로) says its key too.
    for (os, up, down) in [
        (Os::Windows, "Ctrl+Shift+↑", "Ctrl+Shift+↓"),
        (Os::MacOs, "⇧⌘↑", "⇧⌘↓"),
        (Os::Other, "Ctrl+Shift+↑", "Ctrl+Shift+↓"),
    ] {
        ui_bridge::show_shortcuts(&window, os);
        ui_bridge::show_panel_shortcuts(&own, os);
        assert_eq!(said("작업 순서 위로"), both(up), "{os:?}");
        assert_eq!(said("작업 순서 아래로"), both(down), "{os:?}");
        // The keys are the ones the panel's table has for the system.
        let table = |key| rf_ui::keys::panel_shortcut(key, os);
        assert_eq!(table(PanelKey::MoveUp).as_deref(), Some(up), "{os:?}");
        assert_eq!(table(PanelKey::MoveDown).as_deref(), Some(down), "{os:?}");
    }
    // The other buttons of a row have no key of their own.
    let (docked, floating) = said("취소");
    assert!(docked.iter().chain(&floating).all(String::is_empty));
}

#[test]
fn the_jobs_that_wait_have_rows_with_buttons_that_move_them() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_job_move_up(move |i| record.note(format!("up {i}")));
    let record = calls.clone();
    window.on_job_move_down(move |i| record.note(format!("down {i}")));
    let record = calls.clone();
    window.on_job_pause(move |i| record.note(format!("pause {i}")));
    let record = calls.clone();
    window.on_job_resume(move |i| record.note(format!("resume {i}")));
    let record = calls.clone();
    window.on_job_cancel(move |i| record.note(format!("cancel {i}")));
    assert!(labelled(&window, "작업 순서 위로", AccessibleRole::Button).is_empty());

    // One job runs; four wait behind it, in the order of the queue.
    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    let queue = Rc::new(slint::VecModel::from(vec![
        waiting_row("복사 · a → 백업", false, true),
        waiting_row("이동 · b → 백업", true, true),
        waiting_row("복사 · c → 백업", true, true),
        JobRowView {
            title: "일시정지됨".into(),
            paused: true,
            ..waiting_row("복사 · d → 백업", true, false)
        },
    ]));
    window.set_job_queue(ModelRc::from(Rc::clone(&queue)));
    let shows = |detail: &str| !labelled(&window, detail, AccessibleRole::Text).is_empty();
    let top_of = |label: &str| {
        labelled(&window, label, AccessibleRole::Text)
            .remove(0)
            .absolute_position()
            .y
    };
    let ups = || labelled(&window, "작업 순서 위로", AccessibleRole::Button);
    let downs = || labelled(&window, "작업 순서 아래로", AccessibleRole::Button);
    let enabled = |buttons: &[ElementHandle]| -> Vec<Option<bool>> {
        buttons
            .iter()
            .map(ElementHandle::accessible_enabled)
            .collect()
    };
    // Two of them show at once under the panes, below the running job's row and in the
    // queue's order; the list scrolls for the others.
    assert!(shows("복사 · a → 백업") && shows("이동 · b → 백업"));
    assert!(!shows("복사 · d → 백업"));
    assert!(top_of("복사 중") < top_of("복사 · a → 백업"));
    assert!(top_of("복사 · a → 백업") < top_of("이동 · b → 백업"));
    // The first cannot go up; each button names its job by its row, the running one being
    // row 0, and a button that is off does nothing.
    assert_eq!(enabled(&ups()), [Some(false), Some(true)]);
    assert_eq!(enabled(&downs()), [Some(true), Some(true)]);
    ups()[1].invoke_accessible_default_action();
    downs()[0].invoke_accessible_default_action();
    ups()[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["up 2", "down 1"]);
    // A job that waits is paused and cancelled as a running one.
    let pauses = labelled(&window, "일시정지", AccessibleRole::Button);
    assert_eq!(pauses.len(), 3, "the running job's, and two that wait");
    pauses[2].invoke_accessible_default_action();
    labelled(&window, "취소", AccessibleRole::Button)
        .remove(2)
        .invoke_accessible_default_action();
    assert_eq!(calls.take(), ["pause 2", "cancel 2"]);

    // The keys on the last job that waits (the line after the running job's and the three
    // before it): the list scrolls to it. It cannot go down; paused in the queue, it offers
    // to go on.
    window.set_panel_line(4);
    window.set_panel_button(2);
    window.invoke_focus_panel();
    slint::platform::update_timers_and_animations();
    assert!(shows("복사 · c → 백업") && shows("복사 · d → 백업"));
    assert!(!shows("복사 · a → 백업"));
    assert_eq!(enabled(&ups()), [Some(true), Some(true)]);
    assert_eq!(enabled(&downs()), [Some(true), Some(false)]);
    downs()[1].invoke_accessible_default_action();
    ups()[1].invoke_accessible_default_action();
    labelled(&window, "계속", AccessibleRole::Button)
        .remove(0)
        .invoke_accessible_default_action();
    assert_eq!(calls.take(), ["up 4", "resume 4"]);

    // With only jobs that wait, the panel shows too, and its rows count from 0.
    rows.remove(0);
    slint::platform::update_timers_and_animations();
    assert_eq!(ups().len(), 2);
    ups()[1].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["up 3"]);
}

#[test]
fn the_job_panel_goes_to_a_window_of_its_own_and_back() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_job_pause(move |i| record.note(format!("main pause {i}")));
    let rows = Rc::new(slint::VecModel::from(vec![JobRowView {
        current: "a.bin".into(),
        ..job_row("복사 중")
    }]));
    let queue = Rc::new(slint::VecModel::from(vec![waiting_row(
        "복사 · b → 백업",
        false,
        false,
    )]));
    let recent = Rc::new(slint::VecModel::from(vec![recent_row(
        "복사했습니다",
        false,
    )]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    window.set_job_queue(ModelRc::from(Rc::clone(&queue)));
    window.set_recent_rows(ModelRc::from(Rc::clone(&recent)));
    window.set_recent_title(rf_ui::words::recent_head(1).into());
    let in_main = |label: &str, role| labelled(&window, label, role).len();
    assert_eq!(in_main("복사 중", AccessibleRole::Text), 1);
    assert_eq!(in_main("일시정지", AccessibleRole::Button), 2);
    assert_eq!(in_main("최근 완료 1개", AccessibleRole::Text), 1);

    // The window of its own, with the same models, as the controller gives them to both.
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    own.set_window_title("작업 - 앱".into());
    own.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    own.set_job_queue(ModelRc::from(Rc::clone(&queue)));
    own.set_recent_rows(ModelRc::from(Rc::clone(&recent)));
    own.set_recent_title(rf_ui::words::recent_head(1).into());
    let record = calls.clone();
    own.on_job_pause(move |i| record.note(format!("own pause {i}")));
    let record = calls.clone();
    own.on_job_move_up(move |i| record.note(format!("own up {i}")));
    let record = calls.clone();
    own.on_recent_toggled(move || record.note("own toggled"));
    own.show().expect("the window shows");
    let in_own = |label: &str, role| labelled_in(&own, label, role).len();

    // 별도 창: the panel leaves the main window, which keeps no row and no button of it, and
    // shows in its own.
    window.set_jobs_window(true);
    slint::platform::update_timers_and_animations();
    for (label, role) in [
        ("복사 중", AccessibleRole::Text),
        ("a.bin", AccessibleRole::Text),
        ("일시정지", AccessibleRole::Button),
        ("작업 순서 위로", AccessibleRole::Button),
        ("최근 완료 1개", AccessibleRole::Text),
    ] {
        assert_eq!(in_main(label, role), 0, "{label} in the main window");
        assert!(in_own(label, role) >= 1, "{label} in its own window");
    }
    // The buttons there are the same callbacks.
    labelled_in(&own, "일시정지", AccessibleRole::Button)[0].invoke_accessible_default_action();
    labelled_in(&own, "펼치기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["own pause 0", "own toggled"]);
    // A change of the model shows there at once: the same rows, not a copy of them.
    rows.set_row_data(
        0,
        JobRowView {
            current: "b.bin".into(),
            ..rows.row_data(0).expect("a row")
        },
    );
    assert_eq!(in_own("b.bin", AccessibleRole::Text), 1);
    assert_eq!(in_own("a.bin", AccessibleRole::Text), 0);
    queue.push(waiting_row("이동 · c → 백업", true, false));
    assert_eq!(in_own("작업 순서 위로", AccessibleRole::Button), 2);

    // Back under the panes (the menu again, or the window's close button): the main window
    // shows the panel as the models are now.
    own.hide().expect("the window hides");
    window.set_jobs_window(false);
    slint::platform::update_timers_and_animations();
    assert_eq!(in_main("b.bin", AccessibleRole::Text), 1);
    assert_eq!(in_main("작업 순서 위로", AccessibleRole::Button), 2);
    labelled(&window, "일시정지", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["main pause 0"]);
}

#[test]
fn the_job_window_takes_the_panels_keys_shows_the_theme_and_says_when_it_is_empty() {
    i_slint_backend_testing::init_no_event_loop();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    let calls = Calls::default();
    let record = calls.clone();
    let down = special(Key::DownArrow);
    own.on_panel_key(move |text, ctrl, shift, _, _| {
        let used = text == down.as_str();
        record.note(format!(
            "{} {ctrl} {shift}",
            if used { "↓" } else { "other" }
        ));
        used
    });
    own.show().expect("the window shows");
    // With nothing to show, it says so.
    let empty = || labelled_in(&own, "진행 중인 작업이 없습니다", AccessibleRole::Text).len();
    assert_eq!(empty(), 1);
    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    own.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    assert_eq!(empty(), 0);
    // The theme of the settings, as the main window's and the notice window's.
    ui_bridge::follow_theme(&own);
    for (choice, dark) in [(1, false), (2, true), (3, true), (1, false)] {
        own.set_theme_choice(choice);
        slint::platform::update_timers_and_animations();
        assert_eq!(own.global::<Theme<'_>>().get_dark(), dark, "{choice}");
    }
    // Its keys go to the panel's handler, the modifiers with them (the keys that move a job).
    let send = |keys: &[&str]| {
        for key in keys {
            own.window().dispatch_event(WindowEvent::KeyPressed {
                text: (*key).into(),
            });
        }
        for key in keys.iter().rev() {
            own.window().dispatch_event(WindowEvent::KeyReleased {
                text: (*key).into(),
            });
        }
    };
    own.invoke_take_keys();
    send(&[&special(Key::DownArrow)]);
    send(&[
        &special(Key::Control),
        &special(Key::Shift),
        &special(Key::UpArrow),
    ]);
    let seen = calls.take();
    assert_eq!(seen.first().map(String::as_str), Some("↓ false false"));
    assert_eq!(seen.last().map(String::as_str), Some("other true true"));
    // The ring of the keyboard cursor shows on the button the state names.
    own.set_panel_line(0);
    own.set_panel_button(1);
    assert_eq!(labelled_in(&own, "취소", AccessibleRole::Button).len(), 1);

    // While a dialog shows over the main window the panel waits, as the one under the panes
    // does under a dialog: no key and no click reaches it, and a click asks for the main window.
    let record = calls.clone();
    own.on_job_cancel(move |i| record.note(format!("cancel {i}")));
    let record = calls.clone();
    own.on_blocked_clicked(move || record.note("to the main window"));
    let cancel = labelled_in(&own, "취소", AccessibleRole::Button).remove(0);
    cancel.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(calls.take(), ["cancel 0"]);
    own.set_blocked(true);
    slint::platform::update_timers_and_animations();
    send(&[&special(Key::DownArrow)]);
    assert_eq!(calls.take(), Vec::<String>::new());
    cancel.mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(calls.take(), ["to the main window"]);
    own.set_blocked(false);
    slint::platform::update_timers_and_animations();
    cancel.mock_single_click(slint::platform::PointerEventButton::Left);
    send(&[&special(Key::DownArrow)]);
    assert_eq!(calls.take(), ["cancel 0", "↓ false false"]);
}

#[test]
fn the_job_window_at_its_smallest_holds_the_panel_with_every_list_open() {
    i_slint_backend_testing::init_no_event_loop();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    own.window().set_size(LogicalSize::new(520.0, 460.0));
    // Two jobs run (one in each lane), one waits, and both lists are open.
    let rows = Rc::new(slint::VecModel::from(vec![
        JobRowView {
            current: "a.bin".into(),
            graphed: true,
            ..job_row("복사 중")
        },
        job_row("이름 바꾸는 중"),
    ]));
    own.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    own.set_job_queue(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        waiting_row("복사 · b → 백업", false, false),
    ]))));
    own.set_recent_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        recent_row("복사했습니다", false),
        recent_row("이동했습니다", false),
    ]))));
    own.set_recent_title(rf_ui::words::recent_head(2).into());
    own.set_recent_open(true);
    own.set_history_title("되돌리기 기록 1개".into());
    own.set_history_open(true);
    own.set_history_heads(1);
    own.set_history_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        HistoryRowView {
            head: true,
            title: "되돌릴 수 있음 1개".into(),
            line: -1,
            ..HistoryRowView::default()
        },
        HistoryRowView {
            title: "이름 바꾸기: a.txt → b.txt".into(),
            button: "되돌리기".into(),
            next: true,
            enabled: true,
            heads_before: 1,
            ..HistoryRowView::default()
        },
    ]))));
    own.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    let panel = labelled_in(&own, "작업", AccessibleRole::Groupbox).remove(0);
    let bottom = panel.absolute_position().y + panel.size().height;
    assert!(
        bottom <= 460.0,
        "the panel is {bottom}px tall in a window of 460px"
    );
    // Its last button is within the window, at its narrowest too.
    let undo = labelled_in(&own, "되돌리기", AccessibleRole::Button).remove(0);
    let (at, size) = (undo.absolute_position(), undo.size());
    assert!(at.y + size.height <= 460.0 && at.x + size.width <= 520.0);
    let down = labelled_in(&own, "작업 순서 아래로", AccessibleRole::Button).remove(0);
    assert!(down.absolute_position().x + down.size().width <= 520.0);
}

/// The rule of the floating job window (LAY-09, THEME-07): what its panel does not hold at the
/// largest look is reached by scrolling, by the wheel and by the keys, which bring their line into
/// view. (A guard of the rule more than of a size: the testing backend shapes the text with the
/// fonts of the machine it runs on, which differ between machines, so the panel is made taller
/// than the window by its rows, whose buttons and padding have fixed heights. The waiting job's
/// row, measured with this machine's fonts, Inter and `WenQuanYi Zen Hei`: it wants 533px, so at
/// the least width, 520px, its four buttons give up 3.25px of their padding each, their words
/// still inside; the check of their ends against 520px below fails only under 455px.)
#[test]
fn the_job_window_scrolls_to_what_the_largest_look_does_not_hold() {
    i_slint_backend_testing::init_no_event_loop();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    ui_bridge::follow_theme(&own);
    own.window().set_size(LogicalSize::new(520.0, 460.0));
    own.set_density(2);
    own.set_font_scale(130);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        ui_bridge::shown_theme(&own),
        theme::scaled(tokens_of(0), Density::Roomy, FontScale::Largest)
    );
    // Four jobs run, two wait, and both lists are open with three lines each.
    let running: Vec<JobRowView> = ["복사 중", "이동 중", "삭제 중", "이름 바꾸는 중"]
        .into_iter()
        .map(job_row)
        .collect();
    own.set_job_rows(ModelRc::from(Rc::new(slint::VecModel::from(running))));
    own.set_job_queue(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        waiting_row("복사 · b → 백업", false, true),
        waiting_row("복사 · c → 백업", true, false),
    ]))));
    own.set_recent_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        recent_row("복사했습니다", false),
        recent_row("이동했습니다", false),
        recent_row("삭제했습니다", false),
    ]))));
    own.set_recent_title(rf_ui::words::recent_head(3).into());
    own.set_recent_open(true);
    own.set_history_title("되돌리기 기록 3개".into());
    own.set_history_open(true);
    own.set_history_heads(1);
    own.set_history_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        history_head("되돌릴 수 있음 3개", 0),
        history_row("이름 바꾸기: a.txt → b.txt", "", 0, 0, 1),
        history_row("새 폴더: c", "", 1, 1, 1),
        history_row("복사: d", "마지막", 2, 2, 1),
    ]))));
    own.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    let (width, height) = (520.0, 460.0);
    let panel = || labelled_in(&own, "작업", AccessibleRole::Groupbox).remove(0);
    let in_view = |element: &ElementHandle| {
        let (at, size) = (element.absolute_position(), element.size());
        at.y >= 0.0 && at.y + size.height <= height && at.x + size.width <= width
    };
    // Whether the last button of the panel shows whole: that of a line of 되돌리기 기록 (the
    // window, as a list, shows the elements in its view only), and the first job's name.
    let last_shows = || {
        labelled_in(&own, "되돌리기", AccessibleRole::Button)
            .iter()
            .any(in_view)
    };
    let first_shows = || {
        labelled_in(&own, "복사 중", AccessibleRole::Text)
            .iter()
            .any(in_view)
    };
    // The panel is taller than the window (four rows with 44px buttons and 24px of padding each,
    // and the lists' lines): its last button is below the window at first.
    assert!(panel().size().height > height);
    assert!(first_shows());
    assert!(!last_shows());
    // A waiting job's four buttons lie within the window's least width.
    for down in labelled_in(&own, "작업 순서 아래로", AccessibleRole::Button) {
        let end = down.absolute_position().x + down.size().width;
        assert!(
            end <= width,
            "a waiting job's 아래로 ends at {end}px of {width}"
        );
    }
    // The keys on the last line of 되돌리기 기록 (after the four jobs, the two that wait, the head
    // of 최근 완료 and its three lines, and the head of 되돌리기 기록): the window scrolls to it.
    own.set_panel_line(4 + 2 + 1 + 3 + 1 + 2);
    own.set_panel_button(0);
    slint::platform::update_timers_and_animations();
    assert!(last_shows(), "the keys' line comes into view");
    assert!(!first_shows());
    // Back on the first job: it comes back into view.
    own.set_panel_line(0);
    slint::platform::update_timers_and_animations();
    assert!(first_shows());
    assert!(!last_shows());
    // The wheel over the jobs' rows (left of their buttons) scrolls the window as far as the last
    // button, whole.
    let name = labelled_in(&own, "복사 중", AccessibleRole::Text).remove(0);
    let point = name.absolute_position();
    for _ in 0..20 {
        own.window().dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(point.x + 4.0, point.y + 4.0),
            delta_x: 0.0,
            delta_y: -120.0,
        });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(500));
    }
    assert!(last_shows(), "the wheel reaches the last button");
}

#[test]
fn the_job_panel_takes_the_keys_while_it_shows() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    // The panel uses ↓ (as its arrows, Space, Enter and Esc); F12 is the window's.
    let down = special(Key::DownArrow);
    window.on_panel_key(move |text, _, _, _, _| {
        let used = text == down.as_str();
        record.note(if used { "panel ↓" } else { "panel other" });
        used
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    // Without a job the panel does not show, and does not take the keys.
    window.invoke_focus_panel();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);

    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    window.set_panel_line(0);
    window.set_panel_button(1);
    window.invoke_focus_panel();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["panel ↓"]);
    // A key the panel does not use goes on to the window's keys.
    press(&window, Key::F12);
    assert_eq!(calls.take(), ["panel other", "key"]);

    // The panel goes with its last job: the keys go back to the panes.
    rows.remove(0);
    // The window takes the keys from the panel as it goes; the panes take them a moment later.
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    slint::platform::update_timers_and_animations();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

#[test]
fn the_view_menu_gives_the_tree_the_keys() {
    let window = window();
    let calls = Calls::default();
    // As the controller does: the command gives the tree the keys.
    let weak = window.as_weak();
    window.on_command(move |name| {
        if name == "focus-tree"
            && let Some(window) = weak.upgrade()
        {
            window.invoke_focus_tree(0);
        }
    });
    let record = calls.clone();
    window.on_tree_key(move |_, _, _, _, _, _| {
        record.note("tree");
        true
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });

    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    choose_item(&window, "폴더 트리");
    ElementHandle::find_by_accessible_label(&window, "폴더 트리로 가기")
        .next()
        .expect("the menu shows it")
        .mock_single_click(slint::platform::PointerEventButton::Left);
    // The menus have closed, giving the keys back to what had them; the tree takes them then.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    slint::platform::update_timers_and_animations();

    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["tree"]);

    // A choice in a sub-menu, opened from the tree, gives the keys back to the tree.
    window.invoke_show_view_menu();
    for _ in 0..4 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::RightArrow);
    for _ in 0..3 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::Return);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["tree"]);
    // From the panes, back to the panes.
    window.invoke_focus_panes();
    window.invoke_show_view_menu();
    for _ in 0..4 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::RightArrow);
    for _ in 0..3 {
        press(&window, Key::DownArrow);
    }
    press(&window, Key::Return);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

/// Lets the timers that give the keys back a moment later run.
fn settle() {
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(20));
    slint::platform::update_timers_and_animations();
}

/// Gives a part of the window the keys.
type GiveKeys = fn(&MainWindow);

#[test]
fn a_window_or_a_sub_menu_gives_the_keys_back_to_the_part_that_had_them() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tree_key(move |_, _, _, _, _, _| {
        record.note("tree");
        true
    });
    let record = calls.clone();
    window.on_panel_key(move |_, _, _, _, _| {
        record.note("panel");
        true
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    let rows = Rc::new(slint::VecModel::from(vec![job_row("복사 중")]));
    window.set_job_rows(ModelRc::from(Rc::clone(&rows)));
    let parts: [(GiveKeys, &str); 3] = [
        (|window: &MainWindow| window.invoke_focus_tree(0), "tree"),
        (MainWindow::invoke_focus_panel, "panel"),
        (MainWindow::invoke_focus_panes, "key"),
    ];
    for (give, owner) in parts {
        // A window over the main window closes.
        give(&window);
        window.set_dialog(DialogKind::Message);
        settle();
        window.set_dialog(DialogKind::None);
        settle();
        press(&window, Key::DownArrow);
        assert_eq!(calls.take(), [owner], "after a window");
        // A choice in a sub-menu of the 보기 menu (테마 ▸ 밝게).
        give(&window);
        window.invoke_show_view_menu();
        for _ in 0..4 {
            press(&window, Key::DownArrow);
        }
        press(&window, Key::RightArrow);
        for _ in 0..3 {
            press(&window, Key::DownArrow);
        }
        press(&window, Key::Return);
        settle();
        press(&window, Key::DownArrow);
        assert_eq!(calls.take(), [owner], "after a sub-menu");
    }
    // A part that has gone meanwhile leaves the keys to the panes.
    window.invoke_focus_tree(0);
    window.set_dialog(DialogKind::Message);
    settle();
    window.set_show_tree(false);
    window.set_dialog(DialogKind::None);
    settle();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

#[test]
fn f6_leaves_the_path_field_and_the_filter_box_unless_a_syllable_is_composed() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    let f6 = special(Key::F6);
    window.on_key(move |text, _, _, _, _, _| {
        record.note(if text == f6.as_str() { "F6" } else { "key" });
        true
    });
    let mut view = window.get_left_pane();
    view.path_text = "/start".into();
    window.set_left_pane(view);

    // F6 goes to the window's keys, which take it on to the next part.
    window.invoke_edit_path(0);
    press(&window, Key::F6);
    assert_eq!(calls.take(), ["F6"]);
    window.invoke_focus_filter();
    press(&window, Key::F6);
    assert_eq!(calls.take(), ["F6"]);
    // Other keys stay with the field, and F6 with a modifier.
    chord(&window, &["x"]);
    chord(&window, &[&special(Key::Shift), &special(Key::F6)]);
    assert_eq!(calls.take(), Vec::<String>::new());

    // Not while a syllable is composed: the field keeps it.
    window.invoke_edit_path(0);
    compose(&window, "ㅅ");
    press(&window, Key::F6);
    window.invoke_focus_filter();
    compose(&window, "ㅅ");
    press(&window, Key::F6);
    assert_eq!(calls.take(), Vec::<String>::new());
}

/// 하위 폴더에서 찾기 goes on from the text in the filter box, so its key works there (Rust tells
/// which it is), but not while a syllable is composed; the other keys stay with the box.
#[test]
fn the_filter_box_hands_the_search_s_key_on() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_filter_key(move |text, ctrl, shift, alt, meta| {
        let search = text.eq_ignore_ascii_case("f") && ctrl && shift && !alt && !meta;
        if search {
            record.note("search");
        }
        search
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    let record = calls.clone();
    window.on_filter_edited(move |text| record.note(format!("filter {text}")));
    let (ctrl, shift) = (special(Key::Control), special(Key::Shift));
    window.invoke_focus_filter();
    chord(&window, &["a"]);
    chord(&window, &[&ctrl, &shift, "F"]);
    chord(&window, &[&ctrl, &shift, "B"]);
    assert_eq!(calls.take(), ["filter a", "search"]);
    compose(&window, "ㅅ");
    chord(&window, &[&ctrl, &shift, "F"]);
    assert_eq!(calls.take(), Vec::<String>::new());
}

#[test]
fn the_view_menu_s_order_items_show_the_key_and_the_direction() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_sort(move |side, column, then| record.note(format!("sort {side} {column} {then}")));
    let record = calls.clone();
    window.on_sort_then(move |side, column| record.note(format!("then {side} {column}")));
    // The left pane by size, descending, then by name, ascending.
    let mut pane = listed_pane(vec![entry("a.txt", EntryKind::File, 10)]);
    let mut view = FolderView::default();
    view.sort_by(rf_vfs::SortKey::Size, false);
    view.sort_by(rf_vfs::SortKey::Size, false);
    view.set_then(Some(rf_vfs::SortKey::Name));
    pane.active_tab_mut().set_view(view);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let open = |path: &[&str]| {
        button.invoke_accessible_default_action();
        for item in path {
            choose_item(&window, item);
        }
    };
    let marked = |title: &str| marked(&window, title);
    open(&["정렬"]);
    assert!(marked("크기"));
    assert!(marked("내림차순"));
    assert!(!marked("오름차순"));
    assert!(marked("폴더 먼저"));
    // The direction chosen: the key's head clicked once more; the one it has already, nothing.
    choose_item(&window, "오름차순");
    assert_eq!(calls.take(), ["sort 0 1 false"]);
    open(&["정렬"]);
    choose_item(&window, "내림차순");
    assert_eq!(calls.take(), Vec::<String>::new());
    for (title, call) in [("라벨", "sort 0 17 false"), ("태그", "sort 0 18 false")] {
        open(&["정렬"]);
        assert!(!marked(title));
        choose_item(&window, title);
        assert_eq!(calls.take(), [call]);
    }
    open(&["정렬", "2차 정렬"]);
    assert!(marked("이름"));
    assert!(!marked("없음"));
    // The second key's direction: its head clicked with Shift (the sub-menu's item, the last
    // of the two that show).
    ElementHandle::find_by_accessible_label(&window, "내림차순")
        .last()
        .expect("the sub-menu shows it")
        .mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(calls.take(), ["sort 0 0 true"]);
}

/// Whether an item `title` of the menu that shows has its check mark: the item's own state
/// (THEME-07), in any panel that shows an item so titled.
fn marked(window: &MainWindow, title: &str) -> bool {
    let rows: Vec<ElementHandle> = menu_rows(window)
        .into_iter()
        .filter(|row| row.accessible_label().as_deref() == Some(title))
        .collect();
    assert!(!rows.is_empty(), "the menu shows {title}");
    rows.iter()
        .any(|row| row.accessible_checked() == Some(true))
}

/// The pattern window as Rust shows it: the last pattern, `*.jpg`, as wildcards ignoring case,
/// in place of the selection.
fn pattern_view(count: &str, problem: &str, ok_enabled: bool) -> PatternView {
    PatternView {
        initial: "*.jpg".into(),
        regex: false,
        ignore_case: true,
        add: false,
        count: count.into(),
        problem: problem.into(),
        ok_enabled,
    }
}

/// A window that shows `view` in the pattern window and notes each of its calls.
fn pattern_window(view: PatternView) -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pattern_edited(move |text| record.note(format!("edited {text}")));
    let record = calls.clone();
    window.on_pattern_accepted(move |text| record.note(format!("accepted {text}")));
    let record = calls.clone();
    window.on_pattern_syntax(move |regex| record.note(format!("regex {regex}")));
    let record = calls.clone();
    window.on_pattern_case(move |ignore| record.note(format!("ignore case {ignore}")));
    let record = calls.clone();
    window.on_pattern_mode(move |add| record.note(format!("add {add}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        true
    });
    window.set_pattern_view(view);
    window.set_dialog(DialogKind::Pattern);
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// The pattern window's 선택: after the toolbar's 선택 under the scrim.
fn select_button(window: &MainWindow) -> ElementHandle {
    labelled(window, "선택", AccessibleRole::Button)
        .pop()
        .expect("the window's 선택")
}

#[test]
fn the_pattern_window_shows_its_count_and_hands_the_pattern_over() {
    let (window, calls) = pattern_window(pattern_view("맞는 항목 3개", "", true));
    assert_eq!(
        labelled(&window, "맞는 항목 3개", AccessibleRole::Text).len(),
        1
    );
    let field = || labelled(&window, "패턴", AccessibleRole::TextInput).remove(0);
    // The last pattern, all selected: what is typed replaces it.
    assert_eq!(field().accessible_value().as_deref(), Some("*.jpg"));
    chord(&window, &["*"]);
    chord(&window, &["."]);
    chord(&window, &["p"]);
    assert_eq!(calls.take(), ["edited *", "edited *.", "edited *.p"]);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["accepted *.p"]);
    select_button(&window).invoke_accessible_default_action();
    assert_eq!(calls.take(), ["accepted *.p"]);
    // The choices are radio buttons and a box, each named.
    labelled(&window, "정규식", AccessibleRole::RadioButton)[0].invoke_accessible_default_action();
    labelled(&window, "대소문자 무시", AccessibleRole::Checkbox)[0]
        .invoke_accessible_default_action();
    labelled(&window, "선택에 더하기", AccessibleRole::RadioButton)[0]
        .invoke_accessible_default_action();
    assert_eq!(
        calls.take(),
        ["regex true", "ignore case false", "add true"]
    );
    // Esc closes it; no key reached the panes meanwhile.
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

#[test]
fn a_pattern_that_is_no_pattern_says_why_and_holds_the_button() {
    let (window, calls) = pattern_window(pattern_view("", "올바른 정규식이 아닙니다", false));
    assert_eq!(
        labelled(&window, "올바른 정규식이 아닙니다", AccessibleRole::Text).len(),
        1
    );
    assert_eq!(select_button(&window).accessible_enabled(), Some(false));
    select_button(&window).invoke_accessible_default_action();
    press(&window, Key::Return);
    // Tab passes the button over: from 취소 back to the field.
    for _ in 0..5 {
        press(&window, Key::Tab);
    }
    chord(&window, &["x"]);
    assert_eq!(calls.take(), ["edited x"]);
}

#[test]
fn a_pattern_being_composed_holds_the_pattern_window() {
    let (window, calls) = pattern_window(pattern_view("맞는 항목 3개", "", true));
    let field = || labelled(&window, "패턴", AccessibleRole::TextInput).remove(0);
    // The cursor after the text, as after a click there.
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    press(&window, Key::RightArrow);
    // While a syllable is composed, Rust has the pattern before it: neither the button, nor
    // Enter, nor Tab takes it.
    compose(&window, "ㅅ");
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some("*.jpg"));
    assert_eq!(select_button(&window).accessible_enabled(), Some(false));
    select_button(&window).invoke_accessible_default_action();
    press(&window, Key::Return);
    press(&window, Key::Tab);
    assert_eq!(calls.take(), Vec::<String>::new());
    // Committed, the syllable is part of the pattern, which Enter hands over.
    commit_composition(&window, "사");
    slint::platform::update_timers_and_animations();
    assert_eq!(select_button(&window).accessible_enabled(), Some(true));
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["edited *.jpg사", "accepted *.jpg사"]);
}

#[test]
fn the_pattern_window_s_choices_take_the_keys_in_turn() {
    let (window, calls) = pattern_window(pattern_view("맞는 항목 3개", "", true));
    // Tab: 와일드카드/정규식, where ← → choose.
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    press(&window, Key::LeftArrow);
    // Tab: 대소문자 무시, which Space turns off.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    // Tab: 선택 바꾸기/선택에 더하기.
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    assert_eq!(
        calls.take(),
        ["regex true", "regex false", "ignore case false", "add true"]
    );
    // Tab: 취소, then 선택, which Space presses with the field's text.
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["accepted *.jpg"]);
    // Shift+Tab back to 취소, which Enter presses.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// The properties window of one file, `a.txt`, its count of a folder under way when
/// `counting`, and its SHA-256 made when `algorithm` is 2.
fn properties_view(counting: bool, algorithm: i32) -> PropertiesView {
    let facts = [
        ("종류", "텍스트 문서", ""),
        ("위치", "/…/사진/2026", "/home/me/아주 긴 폴더/사진/2026"),
        ("크기", "3 바이트", ""),
        ("속성", "읽기 전용", ""),
    ]
    .map(|(label, value, full)| FactRow {
        label: label.into(),
        value: value.into(),
        full: full.into(),
    });
    let hash = HashRowView {
        name: "a.txt".into(),
        value: if algorithm == 2 {
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".into()
        } else {
            SharedString::new()
        },
        progress: -1.0,
        done: algorithm == 2,
        copied: false,
        matched: false,
    };
    PropertiesView {
        title: "a.txt".into(),
        icon: "document".into(),
        folder: false,
        facts: ModelRc::new(slint::VecModel::from(facts.to_vec())),
        counting,
        count_note: if counting {
            "세는 중…".into()
        } else {
            SharedString::new()
        },
        hashable: true,
        hashing: false,
        algorithm,
        hash_note: SharedString::new(),
        several: false,
        // OS 속성 창 열기 has a test of its own.
        system: false,
        hashes: ModelRc::new(slint::VecModel::from(vec![hash])),
        verdict: SharedString::new(),
        matched: false,
        mismatched: false,
    }
}

/// A window that shows `view` in the properties window and notes each of its calls.
fn properties_window(view: PropertiesView) -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_properties_algorithm(move |number| record.note(format!("algorithm {number}")));
    let record = calls.clone();
    window.on_properties_stop(move || record.note("stop"));
    let record = calls.clone();
    window.on_properties_stop_hashes(move || record.note("stop hashes"));
    let record = calls.clone();
    window.on_properties_copy(move |row| record.note(format!("copy {row}")));
    let record = calls.clone();
    window.on_properties_compare(move |text| record.note(format!("compare {text}")));
    let record = calls.clone();
    window.on_properties_system(move || record.note("system"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        true
    });
    window.set_properties_view(view);
    window.set_dialog(DialogKind::Properties);
    slint::platform::update_timers_and_animations();
    (window, calls)
}

#[test]
fn the_properties_window_shows_its_facts_and_hands_the_choices_over() {
    let (window, calls) = properties_window(properties_view(false, -1));
    for text in ["a.txt", "텍스트 문서", "3 바이트", "읽기 전용"] {
        assert_eq!(
            labelled(&window, text, AccessibleRole::Text).len(),
            1,
            "{text}"
        );
    }
    // A shortened path gives screen readers the whole of it (and the pointer a tooltip).
    let place = labelled(&window, "/…/사진/2026", AccessibleRole::Text).remove(0);
    assert_eq!(
        place.accessible_description().as_deref(),
        Some("/home/me/아주 긴 폴더/사진/2026")
    );
    // No checksum before an algorithm is chosen, and nothing to copy.
    assert!(labelled(&window, "복사", AccessibleRole::Button).is_empty());
    labelled(&window, "SHA-256", AccessibleRole::RadioButton)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["algorithm 2"]);
    // The checksum came: 복사 copies it.
    window.set_properties_view(properties_view(false, 2));
    slint::platform::update_timers_and_animations();
    labelled(&window, "복사", AccessibleRole::Button)
        .pop()
        .expect("the row's 복사")
        .invoke_accessible_default_action();
    assert_eq!(calls.take(), ["copy 0"]);
    // Enter, with no button chosen, closes it; no key reached the panes.
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

#[test]
fn the_properties_window_s_stops_take_the_keys_in_turn() {
    let (window, calls) = properties_window(properties_view(true, 2));
    // Tab: 중지, which Space presses.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["stop"]);
    // Tab: the algorithms, where ← → choose.
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    press(&window, Key::LeftArrow);
    assert_eq!(calls.take(), ["algorithm 3", "algorithm 1"]);
    // Tab: the checksum, which Enter copies.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["copy 0"]);
    // Tab: 비교, which takes what is typed.
    press(&window, Key::Tab);
    chord(&window, &["F"]);
    assert_eq!(calls.take(), ["compare F"]);
    // Tab: 닫기, which Space presses; Shift+Tab goes back to 비교.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);
    press_shifted(&window, Key::Tab);
    chord(&window, &["0"]);
    assert_eq!(calls.take(), ["compare 0"]);
    // The count ended: Tab from 닫기 passes 중지 over, to the algorithms.
    window.set_properties_view(properties_view(false, 2));
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["algorithm 3"]);
}

#[test]
fn checksums_under_way_can_be_stopped_and_made_again_from_the_keys() {
    let mut view = properties_view(false, 2);
    view.hashing = true;
    let (window, calls) = properties_window(view);
    // Tab: the algorithms, where Space chooses the one chosen again.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["algorithm 2"]);
    // Tab: the checksum, which Enter copies.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["copy 0"]);
    // Tab: 계산 중지, which Space presses; a click does the same.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["stop hashes"]);
    labelled(&window, "계산 중지", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["stop hashes"]);
    // Still on 계산 중지, the checksums end: it is gone, the keys are nowhere, and Tab goes
    // from the first stop that shows.
    window.set_properties_view(properties_view(false, 2));
    assert!(labelled(&window, "계산 중지", AccessibleRole::Button).is_empty());
    press(&window, Key::Tab);
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["algorithm 3"]);
}

#[test]
fn a_hash_being_composed_holds_the_compare_field() {
    let (window, calls) = properties_window(properties_view(false, 2));
    let field = || labelled(&window, "비교", AccessibleRole::TextInput).remove(0);
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    chord(&window, &["a"]);
    assert_eq!(calls.take(), ["compare a"]);
    // While a syllable is composed, Rust compares the text before it, and neither Tab nor
    // Enter goes anywhere with the syllable left behind.
    compose(&window, "ㅂ");
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some("a"));
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    commit_composition(&window, "비");
    slint::platform::update_timers_and_animations();
    assert_eq!(calls.take(), ["compare a비"]);
    // Enter in the field closes nothing: the verdict shows as it is typed.
    press(&window, Key::Return);
    assert_eq!(calls.take(), Vec::<String>::new());
    // Committed, Tab leaves it for 닫기.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);
}

#[test]
fn the_menus_end_with_the_properties() {
    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    for (os, item) in [
        (Os::Windows, "속성  (Alt+Enter)"),
        (Os::MacOs, "속성  (⌘I)"),
    ] {
        ui_bridge::show_shortcuts(&window, os);
        labelled(&window, "x.txt", AccessibleRole::ListItem)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
        choose_item(&window, item);
        assert_eq!(commands.take(), ["properties"], "{os:?}");
        // The part without rows has the folder's own, without a key.
        labelled(&window, "항목 목록", AccessibleRole::List)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
        choose_item(&window, "속성");
        assert_eq!(commands.take(), ["folder-properties"], "{os:?}");
    }
}

#[test]
fn the_properties_window_of_one_item_opens_the_system_s_own() {
    let mut view = properties_view(false, 2);
    view.system = true;
    let (window, calls) = properties_window(view);
    labelled(&window, "OS 속성 창 열기", AccessibleRole::Button)
        .remove(0)
        .invoke_accessible_default_action();
    assert_eq!(calls.take(), ["system"]);
    // From the keys: after 비교, before 닫기.
    let field = || labelled(&window, "비교", AccessibleRole::TextInput).remove(0);
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    press(&window, Key::Tab);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["system"]);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["cancelled"]);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["system"]);
    // A window of several items has none.
    let mut several = properties_view(false, 2);
    several.system = false;
    window.set_properties_view(several);
    slint::platform::update_timers_and_animations();
    assert!(labelled(&window, "OS 속성 창 열기", AccessibleRole::Button).is_empty());
}

const NO_ARCHIVE: ArchiveWays = ArchiveWays {
    as_archive: false,
    in_app: false,
};

/// What the item menu offers for one file, one program, one folder, and several items.
const ONE_FILE: MenuFacts = MenuFacts {
    one_file: true,
    runnable: false,
    one_folder: false,
    one_dir: false,
    one_item: true,
    can_restore: false,
    can_eject: false,
    scattered: false,
    archive: NO_ARCHIVE,
    photos: false,
    text: false,
    pdf: false,
    joins: false,
    compares: false,
    dups: false,
};
const ONE_PROGRAM: MenuFacts = MenuFacts {
    runnable: true,
    ..ONE_FILE
};
const ONE_FOLDER: MenuFacts = MenuFacts {
    one_file: false,
    runnable: false,
    one_folder: true,
    one_dir: true,
    one_item: true,
    can_restore: false,
    can_eject: false,
    scattered: false,
    archive: NO_ARCHIVE,
    photos: false,
    text: false,
    pdf: false,
    joins: false,
    compares: false,
    dups: false,
};
const SEVERAL: MenuFacts = MenuFacts {
    one_file: false,
    runnable: false,
    one_folder: false,
    one_dir: false,
    one_item: false,
    can_restore: false,
    can_eject: false,
    scattered: false,
    archive: NO_ARCHIVE,
    photos: false,
    text: false,
    pdf: false,
    joins: false,
    compares: false,
    dups: false,
};

/// Sets what the item menu offers, as `AppState::item_menu` says it.
fn offer(window: &MainWindow, facts: MenuFacts) {
    ui_bridge::show_item_menu(window, facts);
}

#[test]
fn the_item_menu_offers_the_system_s_ways_to_open_an_item() {
    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let shows = |title: &str| {
        ElementHandle::find_by_accessible_label(&window, title)
            .next()
            .is_some()
    };
    let row_menu = |name: &str| {
        labelled(&window, name, AccessibleRole::ListItem)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    ui_bridge::show_shortcuts(&window, Os::Windows);

    // One program, on Windows.
    offer(&window, ONE_PROGRAM);
    for (item, command) in [
        ("관리자 권한으로 실행", "run-as-admin"),
        ("연결 프로그램으로 열기…", "open-with"),
        ("OS 속성 창 열기", "system-properties"),
    ] {
        row_menu("x.txt");
        assert!(!shows("터미널에서 열기  (Shift+F4)"), "not for a file");
        choose_item(&window, item);
        assert_eq!(commands.take(), [command], "{item}");
    }
    // One folder: a terminal there, and no app to open it with.
    offer(&window, ONE_FOLDER);
    row_menu("docs");
    assert!(!shows("연결 프로그램으로 열기…"));
    assert!(!shows("관리자 권한으로 실행"));
    choose_item(&window, "터미널에서 열기  (Shift+F4)");
    assert_eq!(commands.take(), ["open-terminal"]);
    // Several items: none of them.
    offer(&window, SEVERAL);
    row_menu("x.txt");
    for item in [
        "관리자 권한으로 실행",
        "연결 프로그램으로 열기…",
        "터미널에서 열기  (Shift+F4)",
        "OS 속성 창 열기",
    ] {
        assert!(!shows(item), "{item}");
    }
    choose_item(&window, "열기  (Enter)");
    assert_eq!(commands.take(), ["open"]);
    // macOS writes the key its way.
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    offer(&window, ONE_FOLDER);
    row_menu("docs");
    choose_item(&window, "터미널에서 열기  (⇧F4)");
    assert_eq!(commands.take(), ["open-terminal"]);
    // The part without rows: a terminal in the pane's folder, without a key.
    labelled(&window, "항목 목록", AccessibleRole::List)
        .remove(0)
        .mock_single_click(PointerEventButton::Right);
    choose_item(&window, "터미널에서 열기");
    assert_eq!(commands.take(), ["folder-terminal"]);
}

#[test]
fn the_menus_end_with_windows_own_on_windows_and_the_item_menu_shares_on_macos() {
    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    // An item and its key, as a menu of Slint titled it (`menu_item`).
    let shows = |title: &str| menu_item(&window, title).is_some();
    let top = |title: &str| {
        menu_item(&window, title)
            .unwrap_or_else(|| panic!("the menu shows {title}"))
            .absolute_position()
            .y
    };
    let row_menu = || {
        labelled(&window, "x.txt", AccessibleRole::ListItem)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    let blank_menu = || {
        labelled(&window, "항목 목록", AccessibleRole::List)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    let more = "더 많은 옵션 표시  (Shift+F10)";

    // Windows: 더 많은 옵션 표시 with File Explorer's key, at the end of both menus.
    ui_bridge::show_shortcuts(&window, Os::Windows);
    offer(&window, ONE_FILE);
    row_menu();
    assert!(!shows("공유…"), "macOS's");
    assert!(top("OS 속성 창 열기") < top(more));
    choose_item(&window, more);
    assert_eq!(commands.take(), ["more-options"]);
    blank_menu();
    assert!(top("속성") < top(more));
    choose_item(&window, more);
    assert_eq!(commands.take(), ["folder-more-options"]);

    // macOS: no menu of the system's own; 공유… where the system shares, by 경로 복사.
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    window.global::<ItemMenu<'_>>().set_shares(true);
    row_menu();
    assert!(!shows("더 많은 옵션 표시"));
    assert!(top("경로 복사") < top("공유…") && top("공유…") < top("열기  (⌘↓)"));
    choose_item(&window, "공유…");
    assert_eq!(commands.take(), ["share"]);
    blank_menu();
    assert!(!shows("더 많은 옵션 표시"));
    assert!(!shows("공유…"), "for items alone");
    choose_item(&window, "새로 고침  (⌘R)");
    assert_eq!(commands.take(), ["refresh"]);

    // Linux: neither.
    ui_bridge::show_shortcuts(&window, Os::Other);
    window.global::<ItemMenu<'_>>().set_shares(false);
    row_menu();
    assert!(!shows("더 많은 옵션 표시"));
    assert!(!shows("공유…"));
    choose_item(&window, "열기  (Enter)");
    assert_eq!(commands.take(), ["open"]);
}

#[test]
fn windows_own_menu_shows_from_the_keys_where_the_app_s_menus_do() {
    let (window, _calls, models, _tree) = drag_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let noted = || {
        let menu = window.global::<ItemMenu<'_>>();
        (menu.get_at_x(), menu.get_at_y())
    };
    let inside = |pane: &str, (x, y): (f32, f32)| {
        let pane = labelled(&window, pane, AccessibleRole::Groupbox).remove(0);
        let (origin, size) = (pane.absolute_position(), pane.size());
        x > origin.x && x < origin.x + size.width && y > origin.y && y < origin.y + size.height
    };
    for mode in [ViewMode::Details, ViewMode::MediumIcons, ViewMode::List] {
        left_in(&window, &models, mode);
        // By row 1 (x.txt), where the item menu shows from the keys.
        let place = window.invoke_item_menu_place(0, 1);
        window.invoke_show_item_menu(0, 1);
        assert_eq!((place.x, place.y), noted(), "{mode:?}");
        choose_item(&window, "열기  (Enter)");
        // By the top of the list, where the folder's menu shows from the keys: noted too, for
        // its 더 많은 옵션 표시.
        let place = window.invoke_blank_menu_place(0);
        window.invoke_show_blank_menu(0);
        assert_eq!((place.x, place.y), noted(), "{mode:?}");
        assert!(inside("왼쪽 패널", noted()), "{mode:?}: {:?}", noted());
        choose_item(&window, "새로 고침  (F5)");
    }
    // The right pane's places are in the right pane.
    let place = window.invoke_item_menu_place(1, 1);
    assert!(inside("오른쪽 패널", (place.x, place.y)), "{place:?}");
    let place = window.invoke_blank_menu_place(1);
    assert!(inside("오른쪽 패널", (place.x, place.y)), "{place:?}");
}

#[test]
fn the_panes_take_the_keys_once_windows_own_menu_has_closed() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tree_key(move |_, _, _, _, _, _| {
        record.note("tree");
        true
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    window.invoke_focus_tree(0);
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["tree"]);
    window.invoke_menu_closed();
    settle();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

#[test]
fn the_keys_open_the_item_menu_by_its_row_and_the_folder_s_menu() {
    let (window, _calls, models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    ui_bridge::show_shortcuts(&window, Os::Windows);
    offer(&window, ONE_FILE);
    let at = || {
        let menu = window.global::<ItemMenu<'_>>();
        (menu.get_at_x(), menu.get_at_y())
    };
    for mode in [ViewMode::Details, ViewMode::MediumIcons, ViewMode::List] {
        left_in(&window, &models, mode);
        // Row 1 (x.txt), as the menu key asks for it.
        window.invoke_show_item_menu(0, 1);
        choose_item(&window, "연결 프로그램으로 열기…");
        assert_eq!(commands.take(), ["open-with"], "{mode:?}");
        // It noted where it showed, inside the left pane, for the menu of apps.
        let (x, y) = at();
        let pane = labelled(&window, "왼쪽 패널", AccessibleRole::Groupbox);
        let (origin, size) = pane
            .first()
            .map(|pane| (pane.absolute_position(), pane.size()))
            .expect("the left pane");
        assert!(
            x > origin.x && x < origin.x + size.width && y > origin.y && y < origin.y + size.height,
            "{mode:?}: ({x}, {y}) outside the pane"
        );
        // Nothing chosen: the folder's menu.
        window.invoke_show_blank_menu(0);
        choose_item(&window, "새로 고침  (F5)");
        assert_eq!(commands.take(), ["refresh"], "{mode:?}");
    }
}

#[test]
fn the_menu_of_apps_opens_the_file_with_the_one_chosen() {
    let window = window();
    let chosen = Calls::default();
    let record = chosen.clone();
    window.on_open_with_chosen(move |index| record.note(format!("app {index}")));
    window.set_open_with_apps(ModelRc::new(slint::VecModel::from(vec![
        SharedString::from("미리보기 (기본)"),
        SharedString::from("TextEdit"),
    ])));
    window.invoke_show_open_with();
    choose_item(&window, "TextEdit");
    assert_eq!(chosen.take(), ["app 1"]);
    window.invoke_show_open_with();
    choose_item(&window, "미리보기 (기본)");
    assert_eq!(chosen.take(), ["app 0"]);
}

#[test]
fn the_select_menu_says_its_keys_and_runs_the_commands() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "선택", AccessibleRole::Button).remove(0);
    for (os, items) in [
        (
            Os::Windows,
            [
                "모두 선택  (Ctrl+A)",
                "선택 해제  (Esc)",
                "선택 반전  (Ctrl+Shift+I)",
                "패턴으로 선택…  (Ctrl+S)",
                "같은 확장자 선택  (Ctrl+Shift+S)",
            ],
        ),
        (
            Os::MacOs,
            [
                "모두 선택  (⌘A)",
                "선택 해제  (⎋)",
                "선택 반전  (⌥⇧⌘A)",
                "패턴으로 선택…  (⌘S)",
                "같은 확장자 선택  (⇧⌘S)",
            ],
        ),
    ] {
        ui_bridge::show_shortcuts(&window, os);
        for item in items {
            button.invoke_accessible_default_action();
            choose_item(&window, item);
        }
        assert_eq!(
            calls.take(),
            [
                "select-all",
                "clear-selection",
                "invert-selection",
                "select-pattern",
                "select-same-extension"
            ],
            "{os:?}"
        );
    }
}

#[test]
fn the_view_menu_shows_and_hides_the_extensions() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    // On by default, as the names show them.
    assert!(marked(&window, "파일 확장자 보기"));
    choose_item(&window, "파일 확장자 보기");
    assert_eq!(calls.take(), ["toggle-extensions"]);
    window.set_show_extensions(false);
    button.invoke_accessible_default_action();
    assert!(!marked(&window, "파일 확장자 보기"));
    let shown = menu_rows(&window)
        .into_iter()
        .filter(|row| row.accessible_label().as_deref() == Some("파일 확장자 보기"))
        .count();
    assert_eq!(shown, 1);
    press(&window, Key::Escape);
}

#[test]
fn hidden_extensions_leave_the_names_before_them_in_every_view() {
    let window = window();
    let mut pane = listed_pane(vec![
        entry("photos.2026", EntryKind::Dir, 0),
        entry("앨범.2025", EntryKind::Symlink, 0),
        entry(".bashrc", EntryKind::File, 1),
        entry("설계안.pdf", EntryKind::File, 10),
    ]);
    let models = PaneModels::default();
    models.set_show_extensions(false);
    for mode in [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::SmallIcons,
        ViewMode::MediumIcons,
        ViewMode::LargeIcons,
    ] {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        let shown = |name: &str| labelled(&window, name, AccessibleRole::ListItem).len();
        assert_eq!(shown("설계안"), 1, "{mode:?}");
        assert_eq!(shown("설계안.pdf"), 0, "{mode:?}");
        // A folder's name and a dot file's have no extension to leave out, and a link's shows
        // whole (it may lead to a folder).
        assert_eq!(shown("photos.2026"), 1, "{mode:?}");
        assert_eq!(shown("앨범.2025"), 1, "{mode:?}");
        assert_eq!(shown(".bashrc"), 1, "{mode:?}");
    }
    // Shown again: the whole names, at once.
    models.set_show_extensions(true);
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(
        labelled(&window, "설계안.pdf", AccessibleRole::ListItem).len(),
        1
    );
}

#[test]
fn a_list_listed_again_stays_where_it_was_scrolled() {
    let window = window();
    let rows = |modified: Option<std::time::SystemTime>| -> Vec<Entry> {
        (0..3_000)
            .map(|i| {
                let mut row = entry(&format!("f{i:04}"), EntryKind::File, 1);
                row.modified = modified;
                row
            })
            .collect()
    };
    let mut pane = listed_pane(rows(None));
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    window.invoke_scroll_to(0, 2_000);
    let place = |name: &str| {
        labelled(&window, name, AccessibleRole::ListItem)
            .first()
            .map(|row| row.absolute_position().y)
    };
    let before = place("f2000").expect("scrolled to it");
    assert_eq!(place("f0001"), None);
    // F5: the folder is listed again, and every row's date has changed (more rows than the list
    // is told one by one: it starts over its rows). It stays where it was.
    let request = pane.active_tab_mut().reload();
    let handled = pane.handle(LoadEvent::Listed {
        generation: request.generation,
        entries: rows(Some(
            std::time::UNIX_EPOCH + std::time::Duration::from_hours(1),
        )),
    });
    assert!(matches!(handled, rf_ui::pane::Handled::Applied { .. }));
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(place("f2000"), Some(before));
    assert_eq!(place("f0001"), None);
}

#[test]
fn the_menu_of_a_list_s_empty_part_lists_the_folder_again_in_every_view() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(format!("command {name}")));
    let record = calls.clone();
    window.on_pane_activated(move |side| record.note(format!("pane {side}")));
    let mut pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    let models = PaneModels::default();
    for mode in [
        ViewMode::Details,
        ViewMode::MediumIcons,
        ViewMode::Tiles,
        ViewMode::List,
    ] {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        // A right press well below the one item: the folder's menu, in every view.
        let item = labelled(&window, "a.txt", AccessibleRole::ListItem).remove(0);
        let at = item.absolute_position();
        let position = LogicalPosition::new(at.x + 4.0, at.y + 300.0);
        let button = slint::platform::PointerEventButton::Right;
        window
            .window()
            .dispatch_event(WindowEvent::PointerPressed { position, button });
        window
            .window()
            .dispatch_event(WindowEvent::PointerReleased { position, button });
        assert_eq!(
            shown_menu(&window).as_deref(),
            Some("폴더 메뉴"),
            "{mode:?}"
        );
        choose_item(&window, "새로 고침  (F5)");
        assert_eq!(calls.take(), ["pane 0", "command refresh"], "{mode:?}");
    }
}

#[test]
fn a_choice_in_a_pane_s_menu_gives_the_keys_to_the_panes() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tree_key(move |_, _, _, _, _, _| {
        record.note("tree");
        true
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    // The tree has the keys; a right click on the left list's empty part, and its 새로 고침.
    window.invoke_focus_tree(0);
    let item = labelled(&window, "a.txt", AccessibleRole::ListItem).remove(0);
    let at = item.absolute_position();
    let position = LogicalPosition::new(at.x + 4.0, at.y + 300.0);
    let button = slint::platform::PointerEventButton::Right;
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    choose_item(&window, "새로 고침  (F5)");
    settle();
    // The pane it was of has the keys now, as after a click in it.
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
}

#[test]
fn the_menu_of_a_list_s_empty_part_undoes_and_does_again_while_it_can() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let menu = window.global::<ItemMenu<'_>>();
    for (undo, redo, called) in [
        (false, false, vec![]),
        (true, false, vec!["undo"]),
        (false, true, vec!["redo"]),
        (true, true, vec!["undo", "redo"]),
    ] {
        menu.set_can_undo(undo);
        menu.set_can_redo(redo);
        for item in ["되돌리기  (Ctrl+Z)", "다시 실행  (Ctrl+Y)"] {
            window.invoke_show_blank_menu(0);
            choose_item(&window, item);
            // A disabled item leaves the menu open.
            press(&window, Key::Escape);
        }
        assert_eq!(calls.take(), called, "undo {undo}, redo {redo}");
    }
}

/// A preview of `name` of `kind`, with `note`.
fn preview_of(kind: PreviewKind, name: &str, note: &str) -> PreviewView {
    PreviewView {
        kind,
        name: name.into(),
        icon: "file".into(),
        facts: "파일 · 3 KB · 2026-10-30 09:12".into(),
        note: note.into(),
        ..PreviewView::default()
    }
}

fn picture(width: u32, height: u32) -> slint::Image {
    slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
        width, height,
    ))
}

/// The rows the file `name` shows that has `text`.
fn lines(name: &str, text: &str) -> ModelRc<PreviewLine> {
    use rf_preview::shown::{Shown, shown};
    let rows = ShownLines::new(Tones::of(&theme::Builtin::Light.tokens()));
    rows.show(match shown(name, text, true) {
        Shown::Lines(lines) => Rows::Lines(lines.into()),
        Shown::Table(table) => Rows::Table(table.into()),
    });
    ModelRc::new(rows)
}

#[test]
fn the_preview_panel_shows_an_image_a_text_and_why_it_shows_nothing() {
    let window = window();
    window.set_show_preview(true);
    let panel = labelled(&window, "미리 보기", AccessibleRole::Groupbox);
    assert_eq!(panel.len(), 1);
    let panel_width = panel[0].size().width;
    assert_eq!(
        labelled(&window, "미리 볼 항목이 없습니다", AccessibleRole::Text).len(),
        1
    );

    // An image as large as it is, when it fits.
    window.set_preview(PreviewView {
        image: picture(40, 20),
        ..preview_of(PreviewKind::Image, "사진.png", "40 × 20")
    });
    let image = labelled(&window, "사진.png", AccessibleRole::Image);
    assert_eq!(image.len(), 1);
    assert_eq!(image[0].size(), LogicalSize::new(40.0, 20.0));
    assert_eq!(labelled(&window, "40 × 20", AccessibleRole::Text).len(), 1);
    // A wide one fits the panel, its sides as they were.
    window.set_preview(PreviewView {
        image: picture(1600, 400),
        ..preview_of(PreviewKind::Image, "넓은.png", "1600 × 400")
    });
    let size = labelled(&window, "넓은.png", AccessibleRole::Image)[0].size();
    assert!(size.width < panel_width, "{size:?} in {panel_width}");
    assert!((size.width / size.height - 4.0).abs() < 0.05, "{size:?}");

    // A text, its lines and its encoding.
    window.set_preview(PreviewView {
        lines: lines("메모.txt", "첫 줄입니다\n둘째 줄\n"),
        ..preview_of(PreviewKind::Text, "메모.txt", "EUC-KR")
    });
    assert_eq!(
        labelled(&window, "첫 줄입니다", AccessibleRole::Text).len(),
        1
    );
    assert_eq!(labelled(&window, "EUC-KR", AccessibleRole::Text).len(), 1);
    assert_eq!(labelled(&window, "메모.txt", AccessibleRole::Text).len(), 1);

    // A folder's count, and a file that cannot be shown.
    window.set_preview(preview_of(PreviewKind::Folder, "문서", "항목 12개"));
    assert_eq!(
        labelled(&window, "항목 12개", AccessibleRole::Text).len(),
        1
    );
    window.set_preview(preview_of(
        PreviewKind::Unavailable,
        "깨진.png",
        "미리 볼 수 없습니다",
    ));
    assert_eq!(
        labelled(&window, "미리 볼 수 없습니다", AccessibleRole::Text).len(),
        1
    );
    assert!(labelled(&window, "깨진.png", AccessibleRole::Image).is_empty());
}

/// The bytes 0, 1, 2 …, so many in a row.
fn byte_rows(count: u8, width: usize) -> ModelRc<PreviewLine> {
    let rows = ShownLines::new(Tones::of(&theme::Builtin::Light.tokens()));
    let bytes: Vec<u8> = (0..count).collect();
    rows.show(Rows::Bytes(bytes.into(), width));
    ModelRc::new(rows)
}

#[test]
fn the_reader_of_the_screen_hears_the_letters_of_a_file() {
    let window = window();
    window.set_show_preview(true);
    let heard = |text: &str| labelled(&window, text, AccessibleRole::Text);
    // Code: no marks, and those it has itself.
    window.set_preview(PreviewView {
        lines: lines("a.rs", "    let a = \"**b**\"; // <u>\n"),
        ..preview_of(PreviewKind::Text, "a.rs", "UTF-8")
    });
    assert_eq!(heard("let a = \"**b**\"; // <u>").len(), 1);
    // A document: its heading is larger than its text, and what is quoted stands further in.
    window.set_preview(PreviewView {
        lines: lines("a.md", "# 제목\n\n본문 **굵게**\n\n> 인용\n"),
        ..preview_of(PreviewKind::Text, "a.md", "UTF-8")
    });
    let [heading, body, quote] = ["제목", "본문 굵게", "인용"].map(|text| {
        let mut found = heard(text);
        assert_eq!(found.len(), 1, "{text}");
        found.remove(0)
    });
    assert!(heading.size().height > body.size().height);
    assert!(quote.absolute_position().x > body.absolute_position().x);
}

#[test]
fn a_table_has_its_cells_in_columns_and_scrolls_across() {
    let window = window();
    window.set_show_preview(true);
    let rows = "이름,설명,값\n가,첫째 줄의 긴 설명입니다,1\n나,둘째,2\n";
    let view = PreviewView {
        lines: lines("a.csv", rows),
        columns: ModelRc::new(slint::VecModel::from(vec![4, 26, 2])),
        ..preview_of(PreviewKind::Text, "a.csv", "UTF-8")
    };
    window.set_preview(view.clone());
    let cell = |text: &str| {
        let mut found = labelled(&window, text, AccessibleRole::Text);
        assert_eq!(found.len(), 1, "{text}");
        found.remove(0).absolute_position()
    };
    // One under the other, and each row lower.
    for column in [
        ["이름", "가", "나"],
        ["설명", "첫째 줄의 긴 설명입니다", "둘째"],
    ] {
        let [title, first, second] = column.map(cell);
        assert!((title.x - first.x).abs() < 0.5 && (title.x - second.x).abs() < 0.5);
        assert!(title.y < first.y && first.y < second.y);
    }
    // The wheel moves a table wider than the panel, and another file starts at its left end.
    assert_eq!(labelled(&window, "값", AccessibleRole::Text).len(), 0);
    let panel = &labelled(&window, "미리 보기", AccessibleRole::Groupbox)[0];
    let (at, size) = (panel.absolute_position(), panel.size());
    let before = cell("설명").x;
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 3.0),
            delta_x: -60.0,
            delta_y: 0.0,
        });
    assert!(
        cell("설명").x < before - 30.0,
        "{} {before}",
        cell("설명").x
    );
    window.set_preview(PreviewView {
        item: 7,
        ..view.clone()
    });
    slint::platform::update_timers_and_animations();
    assert!((cell("설명").x - before).abs() < 0.5);

    // In quick look the keys do, with Shift: without it they lead to the next file.
    window.set_show_preview(false);
    let wide = "아주 넓은 칸이라 카드에도 다 들어가지 않습니다 ".repeat(8);
    window.set_preview(PreviewView {
        item: 8,
        lines: lines("a.csv", &format!("이름,설명\n가,{wide}\n")),
        columns: ModelRc::new(slint::VecModel::from(vec![200, 40])),
        ..view
    });
    window.set_quick_look(true);
    slint::platform::update_timers_and_animations();
    let shift = char::from(Key::Shift).to_string();
    let [left, right] = [Key::LeftArrow, Key::RightArrow].map(|key| char::from(key).to_string());
    let before = cell("이름").x;
    chord(&window, &[&right]);
    assert!((cell("이름").x - before).abs() < 0.5);
    chord(&window, &[&shift, &right]);
    assert!(cell("이름").x < before - 30.0);
    for _ in 0..3 {
        chord(&window, &[&shift, &left]);
    }
    assert!((cell("이름").x - before).abs() < 0.5);
}

/// A preview of the song or the video `name`, which can play and plays: 45 s of 3 minutes.
fn media_of(name: &str, video: bool) -> (PreviewView, PlayerView) {
    let view = PreviewView {
        video,
        ..preview_of(PreviewKind::Media, name, "3:00 · 320 kbps")
    };
    let now = PlayerView {
        shown: true,
        playing: true,
        at: 0.25,
        can_seek: true,
        time: "0:45".into(),
        length: "3:00".into(),
        said: "3분 중 45초".into(),
        volume: 0.5,
        volume_said: "50%".into(),
        ..PlayerView::default()
    };
    (view, now)
}

fn click_on(window: &MainWindow, element: &ElementHandle) {
    let (x, y) = middle(element);
    click_at(window, x, y);
}

#[test]
fn a_song_shows_its_cover_and_its_names() {
    let window = window();
    window.set_show_preview(true);
    let (view, now) = media_of("노래.mp3", false);
    window.set_preview(PreviewView {
        image: picture(40, 40),
        headline: "봄날".into(),
        byline: "가수 · 앨범".into(),
        ..view.clone()
    });
    window.global::<Playback<'_>>().set_now(now.clone());
    let cover = labelled(&window, "노래.mp3", AccessibleRole::Image);
    // No larger than it is, over its names, its bar and its facts.
    assert_eq!(cover[0].size(), LogicalSize::new(40.0, 40.0));
    let tops: Vec<f32> = ["봄날", "가수 · 앨범", "노래.mp3", "3:00 · 320 kbps"]
        .iter()
        .map(|text| {
            labelled(&window, text, AccessibleRole::Text)[0]
                .absolute_position()
                .y
        })
        .collect();
    assert!(tops.is_sorted(), "{tops:?}");
    let place = labelled(&window, "재생 위치", AccessibleRole::Slider);
    let place = place[0].absolute_position().y;
    assert!(tops[1] < place && place < tops[2], "{place} in {tops:?}");

    // One without them, in an archive: its icon and its facts, and nothing to press.
    window.set_preview(view);
    window
        .global::<Playback<'_>>()
        .set_now(PlayerView::default());
    assert_eq!(
        labelled(&window, "재생 위치", AccessibleRole::Slider).len(),
        0
    );
    assert_eq!(
        labelled(&window, "일시 정지", AccessibleRole::Button).len(),
        0
    );
    // What does not play says why.
    window.global::<Playback<'_>>().set_now(PlayerView {
        playing: false,
        can_seek: false,
        trouble: true,
        note: "이 형식을 재생하는 코덱이 없습니다".into(),
        ..now
    });
    let why = labelled(
        &window,
        "이 형식을 재생하는 코덱이 없습니다",
        AccessibleRole::Text,
    );
    assert_eq!(why.len(), 1);
    assert_eq!(labelled(&window, "재생", AccessibleRole::Button).len(), 1);
}

#[test]
fn a_document_fills_its_room_and_turns() {
    let window = window();
    let calls = Calls::default();
    let rooms = Rc::new(RefCell::new(Vec::new()));
    let place = window.global::<DocumentPlace<'_>>();
    let record = Rc::clone(&rooms);
    place.on_room(move |wide, across, down| record.borrow_mut().push((wide, across, down)));
    let record = calls.clone();
    place.on_wheel(move |delta| record.note(format!("wheel {delta}")));
    let record = calls.clone();
    place.on_key(move |text| record.note(format!("key {}", text.as_str().escape_unicode())));

    // While its program starts, the panel says so and tells how large the document may be.
    let opening = "문서를 여는 중입니다";
    window.set_preview(preview_of(PreviewKind::Document, "보고서.docx", opening));
    window.set_show_preview(true);
    settle();
    let shows = |text: &str, role| labelled(&window, text, role);
    assert_eq!(shows(opening, AccessibleRole::Text).len(), 1);
    assert_eq!(shows("보고서.docx", AccessibleRole::Image).len(), 0);
    // Quick look has a room of its own.
    let room = |wide: bool| {
        let rooms = rooms.borrow();
        let told = rooms.iter().rfind(|(of, _, _)| *of == wide);
        told.map(|(_, across, down)| (*across, *down))
            .expect("a room")
    };
    let (across, down) = room(false);
    assert!(across > 100 && down > 100, "{across} {down}");
    assert!(room(true).0 > across, "{:?} {across}", room(true));
    // Its picture fills that, pixel for pixel; one for a smaller room meanwhile fills the width.
    let side = |side: i32| u32::try_from(side).expect("a length");
    for part in [1, 2] {
        window.set_preview(PreviewView {
            image: picture(side(across) / part, side(down) / part),
            ..preview_of(PreviewKind::Document, "보고서.docx", "")
        });
        settle();
        let shown = shows("보고서.docx", AccessibleRole::Image);
        assert_eq!(shown.len(), 1);
        #[expect(clippy::cast_precision_loss, reason = "a length in the window")]
        let width = across as f32;
        assert!((shown[0].size().width - width).abs() < 1.5);
    }
    assert_eq!(shows(opening, AccessibleRole::Text).len(), 0);
    // Its program is gone: the last picture is no larger than it is.
    let ended = "문서를 보여 주던 프로그램이 멈췄습니다";
    window.set_preview(PreviewView {
        image: picture(50, 80),
        ..preview_of(PreviewKind::Document, "보고서.docx", ended)
    });
    settle();
    let last = shows("보고서.docx", AccessibleRole::Image);
    assert_eq!(last[0].size(), LogicalSize::new(50.0, 80.0));
    window.set_preview(PreviewView {
        image: picture(side(across), side(down)),
        ..preview_of(PreviewKind::Document, "보고서.docx", "")
    });
    settle();

    let shown = shows("보고서.docx", AccessibleRole::Image);
    let (x, y) = middle(&shown[0]);
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(x, y),
            delta_x: 0.0,
            delta_y: -60.0,
        });
    assert_eq!(calls.take(), ["wheel -60"]);

    // Its keys turn the document in quick look.
    window.set_show_preview(false);
    window.set_quick_look(true);
    settle();
    let [page_down, home, left] =
        [Key::PageDown, Key::Home, Key::LeftArrow].map(|key| char::from(key).to_string());
    for key in [&page_down, &home, &left] {
        chord(&window, &[key]);
    }
    let said = [page_down, home].map(|key| format!("key {}", key.escape_unicode()));
    assert_eq!(calls.take(), said);
}

#[test]
fn a_song_with_a_long_name_leaves_room_for_the_rest() {
    let window = window();
    let (view, now) = media_of("노래.mp3", false);
    let long = "아주 긴 제목 ".repeat(300);
    window.set_preview(PreviewView {
        image: picture(40, 40),
        headline: long.as_str().into(),
        byline: long.as_str().into(),
        ..view
    });
    window.global::<Playback<'_>>().set_now(now);
    for quick_look in [false, true] {
        window.set_show_preview(!quick_look);
        window.set_quick_look(quick_look);
        settle();
        let names = labelled(&window, &long, AccessibleRole::Text);
        assert_eq!(names.len(), 2, "with quick look {quick_look}");
        for name in names {
            assert!(name.size().height < 90.0, "{:?}", name.size());
        }
        let bar = &labelled(&window, "재생 위치", AccessibleRole::Slider)[0];
        assert!(bar.absolute_position().y < window.window().size().to_logical(1.0).height);
        let cover = &labelled(&window, "노래.mp3", AccessibleRole::Image)[0];
        assert_eq!(cover.size(), LogicalSize::new(40.0, 40.0));
    }
}

#[test]
fn the_bar_of_a_film_seeks_and_plays() {
    let window = window();
    let (view, now) = media_of("영화.mp4", true);
    let calls = Calls::default();
    let bar = window.global::<Playback<'_>>();
    let record = calls.clone();
    bar.on_toggled(move || record.note("toggled".to_owned()));
    let record = calls.clone();
    bar.on_sought(move |part| record.note(format!("sought {part:.1}")));
    let record = calls.clone();
    bar.on_volume_chosen(move |part| record.note(format!("volume {part:.1}")));
    let record = calls.clone();
    bar.on_mute_toggled(move || record.note("mute".to_owned()));
    window.set_preview(PreviewView {
        image: picture(16, 9),
        ..view
    });
    bar.set_now(now.clone());
    for quick_look in [false, true] {
        window.set_show_preview(!quick_look);
        window.set_quick_look(quick_look);
        settle();
        let one = |name: &str, role| {
            let found = labelled(&window, name, role);
            assert_eq!(found.len(), 1, "{name} with quick look {quick_look}");
            found[0].clone()
        };
        // The picture fills the room, and a press on it is one on the button.
        let film = one("영화.mp4", AccessibleRole::Image);
        assert!(film.size().width > 150.0, "{:?}", film.size());
        click_on(&window, &film);
        click_on(&window, &one("일시 정지", AccessibleRole::Button));
        assert_eq!(calls.take(), ["toggled", "toggled"]);
        // A press on the bar goes there, and it follows the pointer until it is let go.
        let place = one("재생 위치", AccessibleRole::Slider);
        let (at, size) = (place.absolute_position(), place.size());
        let point = |part: f32| {
            LogicalPosition::new(
                at.x + 6.0 + (size.width - 12.0) * part,
                at.y + size.height / 2.0,
            )
        };
        let button = slint::platform::PointerEventButton::Left;
        for event in [
            WindowEvent::PointerPressed {
                position: point(0.5),
                button,
            },
            WindowEvent::PointerMoved {
                position: point(0.8),
            },
            WindowEvent::PointerMoved {
                position: LogicalPosition::new(4000.0, at.y),
            },
            WindowEvent::PointerReleased {
                position: point(1.0),
                button,
            },
            WindowEvent::PointerMoved {
                position: point(0.1),
            },
        ] {
            window.window().dispatch_event(event);
        }
        assert_eq!(
            calls.take()[..3],
            ["sought 0.5", "sought 0.8", "sought 1.0"]
        );
        click_on(&window, &one("음량", AccessibleRole::Slider));
        click_on(&window, &one("음소거", AccessibleRole::Button));
        assert_eq!(calls.take(), ["volume 0.5", "mute"]);
    }
    // How long it is is not known: its place cannot be chosen.
    bar.set_now(PlayerView {
        can_seek: false,
        ..now
    });
    let place = labelled(&window, "재생 위치", AccessibleRole::Slider);
    click_on(&window, &place[0]);
    assert_eq!(calls.take(), Vec::<String>::new());
}

#[test]
fn a_reader_hears_where_the_film_is() {
    let window = window();
    let (view, now) = media_of("영화.mp4", true);
    let calls = Calls::default();
    let bar = window.global::<Playback<'_>>();
    let record = calls.clone();
    bar.on_sought(move |part| record.note(format!("sought {part:.2}")));
    let record = calls.clone();
    bar.on_volume_chosen(move |part| record.note(format!("volume {part:.1}")));
    window.set_show_preview(true);
    window.set_preview(view);
    bar.set_now(now);
    let place = &labelled(&window, "재생 위치", AccessibleRole::Slider)[0];
    assert_eq!(place.accessible_value().as_deref(), Some("3분 중 45초"));
    place.invoke_accessible_increment_action();
    place.invoke_accessible_decrement_action();
    assert_eq!(calls.take(), ["sought 0.30", "sought 0.20"]);
    let volume = &labelled(&window, "음량", AccessibleRole::Slider)[0];
    assert_eq!(volume.accessible_value().as_deref(), Some("50%"));
    volume.invoke_accessible_decrement_action();
    assert_eq!(calls.take(), ["volume 0.4"]);
}

/// Shows one file after another, each scrolled down before the next one comes, which begins at its
/// top whatever the height of its rows is.
fn show_files_from_their_tops(in_quick_look: bool) {
    use rf_preview::shown::{Shown, shown};
    let many = |row: &str| {
        (0..300)
            .map(|at| row.replace('@', &at.to_string()))
            .collect::<String>()
    };
    let files = [
        ("a.txt", many("줄 @\n")),
        ("a.md", many("# 줄 @\n")),
        ("a.csv", many("줄 @,칸\n")),
    ];
    let window = window();
    window.set_show_preview(!in_quick_look);
    window.set_quick_look(in_quick_look);
    // The app has one model for the rows of all files.
    let lines = Rc::new(ShownLines::new(Tones::of(&theme::Builtin::Light.tokens())));
    let columns = Rc::new(slint::VecModel::default());
    let mut item = 0;
    let mut show = |(name, text): &(&str, String)| {
        let (rows, widths) = match shown(name, text, true) {
            Shown::Lines(lines) => (Rows::Lines(lines.into()), Vec::new()),
            Shown::Table(table) => (Rows::Table(table.into()), vec![5, 5]),
        };
        lines.show(rows);
        columns.set_vec(widths);
        item += 1;
        window.set_preview(PreviewView {
            item,
            lines: ModelRc::from(Rc::clone(&lines)),
            columns: ModelRc::from(Rc::clone(&columns)),
            ..preview_of(PreviewKind::Text, name, "UTF-8")
        });
        slint::platform::update_timers_and_animations();
    };
    let first = || labelled(&window, "줄 0", AccessibleRole::Text);
    for down in [100.0, 3000.0] {
        for (before, after) in files
            .iter()
            .flat_map(|before| files.iter().map(move |after| (before, after)))
        {
            let names = (before.0, after.0, down);
            show(before);
            let rows = first();
            assert_eq!(rows.len(), 1, "{names:?}");
            let at = rows[0].absolute_position();
            window
                .window()
                .dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(at.x + 5.0, at.y + 40.0),
                    delta_x: 0.0,
                    delta_y: -down,
                });
            slint::platform::update_timers_and_animations();
            assert!(first().iter().all(|row| row.absolute_position().y < at.y));
            show(after);
            let rows = first();
            assert_eq!(rows.len(), 1, "{names:?}");
            let now = rows[0].absolute_position().y;
            assert!((now - at.y).abs() < 20.0, "{names:?}: {now} {}", at.y);
        }
    }
}

#[test]
fn each_file_shows_from_its_top() {
    show_files_from_their_tops(false);
}

#[test]
fn each_file_shows_from_its_top_in_quick_look() {
    show_files_from_their_tops(true);
}

#[test]
fn the_items_of_an_archive_stand_in_the_folders_they_are_in() {
    let window = window();
    window.set_show_preview(true);
    let item = |name: &str, icon, depth, size| Item {
        name: name.to_owned(),
        icon,
        depth,
        size,
    };
    let long = "아주 긴 이름이라 좁은 패널에는 다 들어가지 않는 파일의 이름.txt";
    let rows = ShownLines::new(Tones::of(&theme::Builtin::Light.tokens()));
    rows.show(Rows::Items(
        [
            item("문서", "folder", 0, None),
            item(long, "document", 1, Some(2560)),
            item("a.txt", "document", 0, Some(1024)),
        ]
        .into(),
    ));
    window.set_preview(PreviewView {
        lines: ModelRc::new(rows),
        ..preview_of(PreviewKind::Text, "a.zip", "파일 2개, 폴더 1개")
    });
    let row = |label: &str| {
        let mut found = labelled(&window, label, AccessibleRole::Text);
        assert_eq!(found.len(), 1, "{label}");
        found.remove(0)
    };
    let panel = &labelled(&window, "미리 보기", AccessibleRole::Groupbox)[0];
    let ends = panel.absolute_position().x + panel.size().width;
    let rows = [
        row("문서"),
        row(&format!("{long}, 2.5 KB")),
        row("a.txt, 1 KB"),
    ];
    for pair in rows.windows(2) {
        assert!(pair[0].absolute_position().y < pair[1].absolute_position().y);
    }
    for row in rows {
        // Each is one line, as wide as the panel lets it be.
        assert!(row.absolute_position().x + row.size().width <= ends);
        assert!(row.size().height < 30.0);
    }
    assert_eq!(
        labelled(&window, "파일 2개, 폴더 1개", AccessibleRole::Text).len(),
        1
    );
}

#[test]
fn bytes_stand_in_as_many_columns_as_there_is_room_for() {
    let window = window();
    window.set_show_preview(true);
    window.set_preview(PreviewView {
        lines: byte_rows(16, 16),
        bytes_by_eight: byte_rows(16, 8),
        bytes_by_four: byte_rows(16, 4),
        bytes: true,
        ..preview_of(PreviewKind::Text, "a.bin", "16진수")
    });
    let shows = |text: &str| labelled(&window, text, AccessibleRole::Text).len();
    // The panel is narrow; the card of quick look is not.
    assert_eq!(shows("0004 04 05 06 07 ...."), 1);
    let wide = "00000000  00 01 02 03 04 05 06 07  08 09 0a 0b 0c 0d 0e 0f  ................";
    assert_eq!(shows(wide), 0);
    window.set_quick_look(true);
    assert_eq!(shows(wide), 1);
}

#[test]
fn the_preview_panel_never_takes_the_keys() {
    let window = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    window.set_show_preview(true);
    window.set_preview(PreviewView {
        lines: lines("a.txt", "a\nb\nc\n"),
        ..preview_of(PreviewKind::Text, "a.txt", "UTF-8")
    });
    // A click in the panel, on its text: the panes keep the keys.
    let panel = &labelled(&window, "미리 보기", AccessibleRole::Groupbox)[0];
    let (at, size) = (panel.absolute_position(), panel.size());
    click_at(&window, at.x + size.width / 2.0, at.y + size.height / 3.0);
    let down = char::from(Key::DownArrow).to_string();
    let tab = char::from(Key::Tab).to_string();
    chord(&window, &[&down]);
    chord(&window, &[&tab]);
    assert_eq!(keys.borrow().as_slice(), [down, tab]);
}

#[test]
fn quick_look_takes_every_key_while_it_shows() {
    let window = window();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    let looked = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&looked);
    window.on_quick_look_key(move |text, ctrl, _, _, _| {
        record.borrow_mut().push((text.to_string(), ctrl));
    });
    let closed = Rc::new(RefCell::new(0));
    let record = Rc::clone(&closed);
    window.on_quick_look_closed(move || *record.borrow_mut() += 1);
    window.set_preview(preview_of(PreviewKind::Plain, "a.bin", ""));
    window.set_quick_look(true);
    assert_eq!(
        labelled(&window, "a.bin", AccessibleRole::Text).len(),
        1,
        "its name shows"
    );

    let control = char::from(Key::Control).to_string();
    let [down, left, right, tab, esc, delete] = [
        Key::DownArrow,
        Key::LeftArrow,
        Key::RightArrow,
        Key::Tab,
        Key::Escape,
        Key::Delete,
    ]
    .map(|key| char::from(key).to_string());
    for keys in [
        vec![left.as_str()],
        vec![right.as_str()],
        vec![down.as_str()],
        vec![tab.as_str()],
        vec![delete.as_str()],
        vec!["a"],
        vec![&control, "t"],
        vec![" "],
        vec![esc.as_str()],
    ] {
        chord(&window, &keys);
    }
    // None reached the panes; Rust had them all.
    assert_eq!(keys.borrow().as_slice(), Vec::<String>::new());
    let had: Vec<(String, bool)> = looked
        .borrow()
        .iter()
        .filter(|(text, _)| *text != control)
        .cloned()
        .collect();
    let plain = |text: &str| (text.to_owned(), false);
    assert_eq!(
        had,
        [
            plain(&left),
            plain(&right),
            plain(&down),
            plain(&tab),
            plain(&delete),
            plain("a"),
            ("t".to_owned(), true),
            plain(" "),
            plain(&esc),
        ]
    );

    // The text of a text scrolls with ↑ ↓, which stay in quick look.
    looked.borrow_mut().clear();
    window.set_preview(PreviewView {
        lines: lines("long.txt", &"줄\n".repeat(200)),
        ..preview_of(PreviewKind::Text, "long.txt", "UTF-8")
    });
    chord(&window, &[&down]);
    assert_eq!(looked.borrow().as_slice(), Vec::<(String, bool)>::new());
    assert_eq!(keys.borrow().as_slice(), Vec::<String>::new());

    // A click on the card does nothing; one beside it closes.
    let card = &labelled(&window, "빠른 보기", AccessibleRole::Groupbox)[0];
    let (at, size) = (card.absolute_position(), card.size());
    click_at(&window, at.x + size.width / 2.0, at.y + size.height / 2.0);
    assert_eq!(*closed.borrow(), 0);
    click_at(&window, 4.0, 4.0);
    assert_eq!(*closed.borrow(), 1);

    // Closed, the panes have the keys again.
    window.set_quick_look(false);
    chord(&window, &[&down]);
    assert_eq!(keys.borrow().as_slice(), [down]);
}

#[test]
fn paste_is_off_in_the_menus_while_the_clipboard_holds_no_files() {
    use std::cell::Cell;

    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    // What the clipboard holds now; the menus ask each time they show.
    let files = Rc::new(Cell::new(false));
    let asked = Rc::new(Cell::new(0));
    let (holds, count) = (Rc::clone(&files), Rc::clone(&asked));
    window
        .global::<ItemMenu<'_>>()
        .on_no_files_to_paste(move || {
            count.set(count.get() + 1);
            !holds.get()
        });
    let row_menu = || {
        labelled(&window, "x.txt", AccessibleRole::ListItem)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    let blank_menu = || {
        labelled(&window, "항목 목록", AccessibleRole::List)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    for os in [Os::Windows, Os::MacOs] {
        ui_bridge::show_shortcuts(&window, os);
        let (paste, paste_move) = if os == Os::MacOs {
            ("붙여넣기  (⌘V)", Some("여기로 이동  (⌥⌘V)"))
        } else {
            ("붙여넣기  (Ctrl+V)", None)
        };
        let items = [(paste, "paste-into", "paste")]
            .into_iter()
            .chain(paste_move.map(|item| (item, "paste-move-into", "paste-move")));
        for (item, into, here) in items {
            // No files: the items show, and choosing them does nothing.
            files.set(false);
            row_menu();
            choose_item(&window, item);
            assert_eq!(commands.take(), Vec::<String>::new(), "{os:?} {item}");
            press(&window, Key::Escape);
            blank_menu();
            choose_item(&window, item);
            assert_eq!(commands.take(), Vec::<String>::new(), "{os:?} {item}");
            press(&window, Key::Escape);
            // Files came since (another app copied some): the next menus take them.
            files.set(true);
            row_menu();
            choose_item(&window, item);
            assert_eq!(commands.take(), [into], "{os:?} {item}");
            blank_menu();
            choose_item(&window, item);
            assert_eq!(commands.take(), [here], "{os:?} {item}");
        }
    }
    // Asked as the menus showed, not once for all of them.
    assert!(asked.get() >= 12, "asked {} times", asked.get());
}

#[test]
fn the_menus_have_the_clipboard_with_the_keys_of_the_system() {
    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let commands = Calls::default();
    let record = commands.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let row_menu = || {
        labelled(&window, "x.txt", AccessibleRole::ListItem)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    let blank_menu = || {
        labelled(&window, "항목 목록", AccessibleRole::List)
            .remove(0)
            .mock_single_click(PointerEventButton::Right);
    };
    let view_menu = || {
        labelled(&window, "보기", AccessibleRole::Button)
            .remove(0)
            .invoke_accessible_default_action();
    };
    let shows = |title: &str| {
        ElementHandle::find_by_accessible_label(&window, title)
            .next()
            .is_some()
    };

    // File Explorer's: cut, copy, paste, and its 경로로 복사 in quotes.
    ui_bridge::show_shortcuts(&window, Os::Windows);
    for (item, command) in [
        ("잘라내기  (Ctrl+X)", "cut"),
        ("복사  (Ctrl+C)", "copy-files"),
        ("붙여넣기  (Ctrl+V)", "paste-into"),
    ] {
        row_menu();
        choose_item(&window, item);
        assert_eq!(commands.take(), [command], "{item}");
    }
    row_menu();
    assert!(!shows("여기로 이동"), "Finder's move alone");
    choose_item(&window, "경로 복사");
    for title in ["전체 경로", "이름만", "UNC 경로", "슬래시 형식", "파일 URL"] {
        assert!(shows(title), "{title}");
    }
    choose_item(&window, "따옴표 포함  (Ctrl+Shift+C)");
    assert_eq!(commands.take(), ["copy-path-2"]);
    // The part without items pastes into the pane's folder.
    blank_menu();
    choose_item(&window, "붙여넣기  (Ctrl+V)");
    assert_eq!(commands.take(), ["paste"]);
    // The 보기 menu has 경로 복사 too, for the keyboard (F10).
    view_menu();
    choose_item(&window, "경로 복사");
    choose_item(&window, "파일 URL");
    assert_eq!(commands.take(), ["copy-path-5"]);

    // Finder's: no cut of files, ⌥⌘V moves here, and its 경로 이름 복사 as it is.
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    row_menu();
    assert!(!shows("잘라내기"), "Finder cuts no files");
    choose_item(&window, "여기로 이동  (⌥⌘V)");
    assert_eq!(commands.take(), ["paste-move-into"]);
    row_menu();
    choose_item(&window, "복사  (⌘C)");
    assert_eq!(commands.take(), ["copy-files"]);
    row_menu();
    choose_item(&window, "경로 복사");
    choose_item(&window, "전체 경로  (⌥⌘C)");
    assert_eq!(commands.take(), ["copy-path-0"]);
    blank_menu();
    choose_item(&window, "여기로 이동  (⌥⌘V)");
    assert_eq!(commands.take(), ["paste-move"]);
}

#[test]
fn a_right_click_on_the_other_pane_s_empty_part_makes_it_active_before_its_menu_acts() {
    use slint::platform::PointerEventButton;
    // The left pane has the keys; the right one lists two rows, and the rest of its list has
    // no item.
    let (window, _calls, _models, _tree) = drag_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pane_activated(move |side| record.note(format!("activate {side}")));
    let record = calls.clone();
    window.on_command(move |name| record.note(format!("command {name}")));
    let right = labelled(&window, "오른쪽 패널", AccessibleRole::Groupbox).remove(0);
    let list = right
        .query_descendants()
        .match_accessible_role(AccessibleRole::List)
        .match_predicate(|list| list.accessible_label().as_deref() == Some("항목 목록"))
        .find_first()
        .expect("the right pane's list");
    list.mock_single_click(PointerEventButton::Right);
    choose_item(&window, "붙여넣기  (Ctrl+V)");
    // The pane the menu belongs to has the keys first; then the command acts on it.
    let noted = calls.take();
    let activated = noted.iter().rposition(|call| call == "activate 1");
    let commanded = noted.iter().position(|call| call == "command paste");
    assert!(
        activated.is_some() && commanded.is_some() && activated < commanded,
        "{noted:?}"
    );
    assert!(!noted.contains(&"activate 0".to_owned()), "{noted:?}");
}

/// A point of `element` that no panel of the menu the app draws covers: across its middle (or,
/// for a list, lower down, below a few rows), for a press beside the menu on it.
fn beside_menu(window: &MainWindow, element: &ElementHandle, down: f32) -> LogicalPosition {
    let panels: Vec<(LogicalPosition, LogicalSize)> = menu_panels(window)
        .iter()
        .map(|panel| (panel.absolute_position(), panel.size()))
        .collect();
    let covered = |x: f32, y: f32| {
        panels.iter().any(|(at, size)| {
            x >= at.x && x <= at.x + size.width && y >= at.y && y <= at.y + size.height
        })
    };
    let (at, size) = (element.absolute_position(), element.size());
    let y = at.y + size.height * down;
    (1..20)
        .map(|i| at.x + size.width * f32::from(u8::try_from(i).unwrap_or(1)) / 20.0)
        .find(|&x| !covered(x, y))
        .map(|x| LogicalPosition::new(x, y))
        .expect("a place beside the menu")
}

/// A press and a release of `button` at `position` of the window.
fn button_at(
    window: &MainWindow,
    position: LogicalPosition,
    button: slint::platform::PointerEventButton,
) {
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position });
    window
        .window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
}

/// A press beside a menu of a list only closes it (`docs/ux/keyboard.md`, 메뉴 밖을 누르기): a
/// right press on another row or on the part of a list without rows opens nothing and selects
/// nothing, a left press on a row presses nothing; the next right press opens the menu of what it
/// is on, as the menus Slint drew there did.
#[test]
fn a_press_beside_a_list_s_menu_only_closes_it_and_the_next_one_opens_a_menu() {
    use slint::platform::PointerEventButton;
    let (window, calls, _models, _tree) = drag_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let noted = Calls::default();
    let record = noted.clone();
    window.on_row_menu(move |side, i| record.note(format!("row menu {side} {i}")));
    let record = noted.clone();
    window.on_pane_activated(move |side| record.note(format!("activate {side}")));
    let record = noted.clone();
    window.on_command(move |name| record.note(format!("command {name}")));
    // The menu that shows, by its name for the screen readers.
    let shown = || {
        menu_panels(&window)
            .first()
            .and_then(ElementHandle::accessible_label)
            .map(|name| name.to_string())
    };
    let row = |name: &str| labelled(&window, name, AccessibleRole::ListItem).remove(0);
    let right_list = || {
        labelled(&window, "오른쪽 패널", AccessibleRole::Groupbox)
            .remove(0)
            .query_descendants()
            .match_accessible_role(AccessibleRole::List)
            .match_predicate(|list| list.accessible_label().as_deref() == Some("항목 목록"))
            .find_first()
            .expect("the right pane's list")
    };

    row("x.txt").mock_single_click(PointerEventButton::Right);
    assert_eq!(shown().as_deref(), Some("항목 메뉴"));
    assert_eq!(noted.take(), ["row menu 0 1"]);
    // A right press on a row of the other pane: the menu closes, and that is all.
    button_at(
        &window,
        beside_menu(&window, &row("백업"), 0.5),
        PointerEventButton::Right,
    );
    assert_eq!(shown(), None);
    assert!(!window.get_app_menu_shows());
    assert_eq!(noted.take(), Vec::<String>::new());
    // The next one opens its menu.
    row("백업").mock_single_click(PointerEventButton::Right);
    assert_eq!(shown().as_deref(), Some("항목 메뉴"));
    assert_eq!(noted.take(), ["row menu 1 0"]);
    // A right press on the part of a list without rows: the same.
    button_at(
        &window,
        beside_menu(&window, &right_list(), 0.75),
        PointerEventButton::Right,
    );
    assert_eq!(shown(), None);
    assert_eq!(noted.take(), Vec::<String>::new());
    button_at(
        &window,
        beside_menu(&window, &right_list(), 0.75),
        PointerEventButton::Right,
    );
    assert_eq!(shown().as_deref(), Some("폴더 메뉴"));
    // A left press on a row: the menu closes, and the row is not pressed.
    button_at(
        &window,
        beside_menu(&window, &row("x.txt"), 0.5),
        PointerEventButton::Left,
    );
    assert_eq!(shown(), None);
    assert_eq!(noted.take(), Vec::<String>::new());
    assert_eq!(
        calls.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
        Vec::<(&str, i32, i32)>::new()
    );
    // Its next press is the row's.
    button_at(
        &window,
        beside_menu(&window, &row("x.txt"), 0.5),
        PointerEventButton::Left,
    );
    assert_eq!(
        calls.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
        [("press", 0, 1), ("release", 0, 1)]
    );
}

/// A left click on the part of a list without items makes its pane the active one in 자세히 and
/// the icon views, as it did past the menu Slint had there; in 목록, which takes the press for
/// its sideways scroll, it did not and does not.
#[test]
fn a_left_click_on_a_list_s_empty_part_makes_its_pane_active_as_before() {
    use slint::platform::PointerEventButton;
    let (window, _calls, models, _tree) = drag_window();
    let noted = Calls::default();
    let record = noted.clone();
    window.on_pane_activated(move |side| record.note(format!("activate {side}")));
    for (mode, activates) in [
        (ViewMode::Details, true),
        (ViewMode::MediumIcons, true),
        (ViewMode::Tiles, true),
        (ViewMode::List, false),
    ] {
        left_in(&window, &models, mode);
        let item = labelled(&window, "x.txt", AccessibleRole::ListItem).remove(0);
        let at = item.absolute_position();
        button_at(
            &window,
            LogicalPosition::new(at.x + 4.0, at.y + 300.0),
            PointerEventButton::Left,
        );
        let want: Vec<String> = if activates {
            vec!["activate 0".to_owned()]
        } else {
            Vec::new()
        };
        assert_eq!(noted.take(), want, "{mode:?}");
        assert!(!window.get_app_menu_shows(), "{mode:?}");
    }
}

/// [`drag_window`] at 900x560 at the largest look (넉넉하게, 130 %), with Windows' keys (whose
/// menus of a list end with 더 많은 옵션 표시).
fn largest_list_menus() -> (MainWindow, [PaneModels; 2]) {
    let (window, _calls, models, _tree) = drag_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_density(2);
    window.set_font_scale(130);
    slint::platform::update_timers_and_animations();
    (window, models)
}

/// `window` speaks `lang`, and its item menu and folder's menu offer everything they can: every
/// item they can have shows.
fn offer_everything_in(window: &MainWindow, lang: Lang) -> Localizer {
    let words = Localizer::new(lang);
    ui_bridge::speak_in(window, &words);
    ui_bridge::show_item_menu(
        window,
        MenuFacts {
            one_file: true,
            runnable: true,
            one_folder: true,
            one_dir: true,
            one_item: true,
            can_restore: true,
            can_eject: false,
            scattered: false,
            archive: ArchiveWays {
                as_archive: true,
                in_app: true,
            },
            photos: true,
            text: false,
            pdf: false,
            joins: true,
            compares: true,
            dups: true,
        },
    );
    let menu = window.global::<ItemMenu<'_>>();
    menu.set_shares(true);
    menu.set_can_undo(true);
    menu.set_can_redo(true);
    menu.set_toolbar_shown(false);
    let say = |key: &str| words.text(key, &[]);
    let symlink = say("link-kind-symlink");
    let off = words.text("link-entry-off", &[("name", symlink.as_str().into())]);
    menu.set_links(ModelRc::new(slint::VecModel::from(vec![
        LinkEntry {
            title: say("link-kind-shortcut").into(),
            enabled: true,
        },
        LinkEntry {
            title: off.into(),
            enabled: false,
        },
        LinkEntry {
            title: say("link-kind-junction").into(),
            enabled: true,
        },
    ])));
    slint::platform::update_timers_and_animations();
    words
}

/// Whether the menu the app draws shows an item of the words `title`.
fn menu_shows(window: &MainWindow, title: &str) -> bool {
    menu_rows(window)
        .iter()
        .any(|row| row.accessible_label().as_deref() == Some(title))
}

/// The item menu and its sub-menus fit a 900x560 window at the largest look in Korean and in
/// English, whose words are longer (I18N-01), with every item it can have (`menus_fit`): each
/// inside the window, side by side narrower than it. The app draws it on every system
/// (THEME-07), so this is where each system shows it; at this look it scrolls, and the keys reach
/// its sub-menus.
#[test]
fn the_item_menu_fits_the_smallest_window_in_both_languages() {
    use slint::platform::PointerEventButton;
    let (window, _models) = largest_list_menus();
    for lang in [Lang::Ko, Lang::En] {
        let words = offer_everything_in(&window, lang);
        let say = |key: &str| words.text(key, &[]);
        let open = |subs: &[&str]| {
            labelled(&window, "x.txt", AccessibleRole::ListItem)
                .remove(0)
                .mock_single_click(PointerEventButton::Right);
            for sub in subs {
                key_to_item(&window, &say(sub));
                press(&window, Key::RightArrow);
            }
        };
        open(&[]);
        // Its last item is there (the keys scroll to it).
        key_to_item(&window, &say("command-more-options"));
        menus_fit(&window, &format!("{lang:?} the item menu"), 1);
        press(&window, Key::Escape);
        for sub in [
            "command-copy-path",
            "command-create-link",
            "command-new-file",
        ] {
            open(&[sub]);
            menus_fit(&window, &format!("{lang:?} {sub}"), 2);
            for _ in 0..2 {
                press(&window, Key::Escape);
            }
        }
    }
}

/// The folder's menu and its sub-menu fit the 900x560 window at the largest look in both
/// languages, with every item it can have (툴바 보이기 at the end), as the item menu does.
#[test]
fn the_folder_s_menu_fits_the_smallest_window_in_both_languages() {
    let (window, _models) = largest_list_menus();
    for lang in [Lang::Ko, Lang::En] {
        let words = offer_everything_in(&window, lang);
        let say = |key: &str| words.text(key, &[]);
        let open = |subs: &[&str]| {
            labelled(&window, &say("list-items"), AccessibleRole::List)
                .remove(0)
                .mock_single_click(slint::platform::PointerEventButton::Right);
            for sub in subs {
                key_to_item(&window, &say(sub));
                press(&window, Key::RightArrow);
            }
        };
        open(&[]);
        key_to_item(&window, &say("command-show-toolbar"));
        menus_fit(&window, &format!("{lang:?} the folder's menu"), 1);
        press(&window, Key::Escape);
        open(&["command-new-file"]);
        menus_fit(&window, &format!("{lang:?} command-new-file"), 2);
        for _ in 0..2 {
            press(&window, Key::Escape);
        }
    }
}

/// The menu of 놓을 때 묻기 fits the 900x560 window at the largest look in both languages, from a
/// drop in the window's lower right corner too, where it goes up and to the left.
#[test]
fn the_drop_s_menu_fits_the_smallest_window_in_both_languages() {
    let (window, _models) = largest_list_menus();
    for lang in [Lang::Ko, Lang::En] {
        let words = offer_everything_in(&window, lang);
        let pointer = window.global::<DragPointer<'_>>();
        for (x, y) in [(300.0, 200.0), (890.0, 550.0)] {
            pointer.set_x(x);
            pointer.set_y(y);
            window.invoke_show_drop_menu(true, true, true, true);
            assert!(menu_shows(&window, &words.text("drop-menu-link", &[])));
            menus_fit(&window, &format!("{lang:?} the drop's menu at {x}, {y}"), 1);
            press(&window, Key::Escape);
        }
    }
}

/// The menu of the apps that can open a file fits the 900x560 window at the largest look in both
/// languages, with long names, where the item menu showed.
#[test]
fn the_apps_menu_fits_the_smallest_window_in_both_languages() {
    let (window, _models) = largest_list_menus();
    for lang in [Lang::Ko, Lang::En] {
        let words = offer_everything_in(&window, lang);
        let default = words.text(
            "shell-app-default",
            &[("name", "Visual Studio Code - Insiders".into())],
        );
        let apps: Vec<SharedString> = [default.as_str(), "LibreOffice Writer", "텍스트 편집기"]
            .into_iter()
            .map(SharedString::from)
            .collect();
        window.set_open_with_apps(ModelRc::new(slint::VecModel::from(apps)));
        let menu = window.global::<ItemMenu<'_>>();
        menu.set_at_x(860.0);
        menu.set_at_y(500.0);
        window.invoke_show_open_with();
        assert!(menu_shows(&window, &default));
        menus_fit(&window, &format!("{lang:?} the apps' menu"), 1);
        press(&window, Key::Escape);
    }
}

/// Where the first panel of the menu the app draws starts.
fn menu_at(window: &MainWindow) -> LogicalPosition {
    menu_panels(window)
        .first()
        .map(ElementHandle::absolute_position)
        .expect("a menu shows")
}

/// Whether the menu the app draws starts at `at`, the point it was asked for.
fn menu_starts_at(window: &MainWindow, at: LogicalPosition) -> bool {
    let start = menu_at(window);
    (start.x - at.x).abs() < 0.5 && (start.y - at.y).abs() < 0.5
}

/// The tab menu opens at a right press on a tab, where the press was, as the menu Slint drew there
/// did, and does not show the tab; a left press shows the tab and a middle click closes it, with
/// no menu.
#[test]
fn the_tab_s_menu_shows_where_the_right_press_was() {
    use slint::platform::PointerEventButton;
    let (window, calls) = tab_window();
    let at = centre(&the_tab(&window, "디자인"));
    button_at(&window, at, PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("탭 메뉴"));
    assert!(menu_starts_at(&window, at), "{:?} {at:?}", menu_at(&window));
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Escape);
    assert_eq!(shown_menu(&window), None);
    for (button, call) in [
        (PointerEventButton::Left, "select 0 1"),
        (PointerEventButton::Middle, "close 0 1"),
    ] {
        button_at(&window, at, button);
        assert_eq!(shown_menu(&window), None, "{button:?}");
        assert_eq!(calls.take(), [call], "{button:?}");
    }
}

/// The heads' menu opens at a right press on a head or beside the heads, where the press was, and
/// the press sorts nothing.
#[test]
fn the_heads_menu_shows_where_the_right_press_was() {
    use slint::platform::PointerEventButton;
    let (window, _models, calls) = header_window();
    let (size_at, size) = head_box(&window, "크기");
    let on_head = LogicalPosition::new(size_at.x + size.width / 2.0, size_at.y + size.height / 2.0);
    let (name_at, name_size) = head_box(&window, "이름");
    let beside = LogicalPosition::new(name_at.x - 6.0, name_at.y + name_size.height / 2.0);
    for at in [on_head, beside] {
        button_at(&window, at, PointerEventButton::Right);
        assert_eq!(shown_menu(&window).as_deref(), Some("열 머리 메뉴"));
        assert!(menu_starts_at(&window, at), "{:?} {at:?}", menu_at(&window));
        press(&window, Key::Escape);
    }
    // A right press on a head sorts nothing.
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        Vec::<String>::new()
    );
}

/// The heads' menu does what the one Slint drew did: 열 순서 ▸ moves a column, 모든 열 너비
/// 맞추기 says its key and fits the columns, and after a column chosen or moved the panes have
/// the keys; a fit leaves them where they were (`docs/ux/keyboard.md`, 메뉴의 키).
#[test]
fn the_heads_menu_moves_a_column_and_fits_them_all() {
    use slint::platform::PointerEventButton;
    let (window, _models, calls) = header_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let typing = Calls::default();
    let record = typing.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        true
    });
    let open = || {
        labelled(&window, "크기", AccessibleRole::Button)[0]
            .mock_single_click(PointerEventButton::Right);
    };
    // 크기, 수정한 날짜, 종류 show: 수정한 날짜 moves left of 크기 and right of 종류.
    open();
    key_to_item(&window, "열 순서");
    press(&window, Key::RightArrow);
    key_to_item(&window, "수정한 날짜");
    press(&window, Key::RightArrow);
    choose_item(&window, "왼쪽으로");
    open();
    key_to_item(&window, "열 순서");
    press(&window, Key::RightArrow);
    key_to_item(&window, "수정한 날짜");
    press(&window, Key::RightArrow);
    choose_item(&window, "오른쪽으로");
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["move 0 1 0", "move 0 1 3"]
    );
    // The first column does not move left, the last one not right.
    open();
    key_to_item(&window, "열 순서");
    press(&window, Key::RightArrow);
    key_to_item(&window, "크기");
    press(&window, Key::RightArrow);
    choose_item(&window, "왼쪽으로");
    assert!(window.get_app_menu_shows());
    for _ in 0..3 {
        press(&window, Key::Escape);
    }
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        Vec::<String>::new()
    );
    // A column chosen: the panes have the keys, which the window's keys reach.
    open();
    choose_item(&window, "만든 날짜");
    assert_eq!(
        calls.borrow_mut().drain(..).collect::<Vec<_>>(),
        ["toggle 0 4"]
    );
    chord(&window, &["a"]);
    assert_eq!(typing.take(), ["key a"]);
    // 모든 열 너비 맞추기: each column that shows measures the texts of its rows on screen and
    // takes their width (which the fonts decide).
    open();
    let fit = window.global::<rf_ui::Shortcuts<'_>>().get_fit_columns();
    assert!(!fit.is_empty());
    choose_item(&window, &format!("모든 열 너비 맞추기  ({fit})"));
    let noted: Vec<String> = calls.borrow_mut().drain(..).collect();
    let asked: Vec<String> = noted
        .iter()
        .map(|call| call.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        asked,
        [
            "texts 0 1",
            "width 0 1",
            "texts 0 2",
            "width 0 2",
            "texts 0 3",
            "width 0 3"
        ],
        "{noted:?}"
    );
}

/// A press beside the tab menu only closes it, as one beside a list's menu does
/// (`docs/ux/keyboard.md`, 메뉴 밖을 누르기): a right press on another tab opens nothing, a left
/// press on a tab shows no tab, a middle one closes none; the next press is the tab's: a right one
/// opens its menu.
#[test]
fn a_press_beside_the_tab_s_menu_only_closes_it_and_the_next_one_opens_one() {
    use slint::platform::PointerEventButton;
    let (window, calls) = tab_window();
    let tab = |title: &str| the_tab(&window, title);
    for (button, next) in [
        (PointerEventButton::Right, None),
        (PointerEventButton::Left, Some("select 0 0")),
        (PointerEventButton::Middle, Some("close 0 0")),
    ] {
        tab("디자인").mock_single_click(PointerEventButton::Right);
        assert_eq!(shown_menu(&window).as_deref(), Some("탭 메뉴"));
        // On another tab: the menu closes, and that is all.
        let other = beside_menu(&window, &tab("기획"), 0.5);
        button_at(&window, other, button);
        assert_eq!(shown_menu(&window), None, "{button:?}");
        assert_eq!(calls.take(), Vec::<String>::new(), "{button:?}");
        // The next press is the tab's.
        button_at(&window, other, button);
        match next {
            None => {
                assert_eq!(shown_menu(&window).as_deref(), Some("탭 메뉴"));
                press(&window, Key::Escape);
            }
            Some(call) => assert_eq!(calls.take(), [call], "{button:?}"),
        }
    }
}

/// A press beside the heads' menu only closes it, as one beside a list's menu does: a right press
/// on another head or on a row opens nothing, a left press on a head sorts nothing; the next
/// right press on a head opens the heads' menu, and a left one sorts.
#[test]
fn a_press_beside_the_heads_menu_only_closes_it_and_the_next_one_opens_one() {
    use slint::platform::PointerEventButton;
    let (window, _models, calls) = header_window();
    let noted = || calls.borrow_mut().drain(..).collect::<Vec<_>>();
    let head = |title: &str| labelled(&window, title, AccessibleRole::Button).remove(0);
    head("크기").mock_single_click(PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("열 머리 메뉴"));
    let name = beside_menu(&window, &head("이름"), 0.5);
    button_at(&window, name, PointerEventButton::Right);
    assert_eq!(shown_menu(&window), None);
    assert_eq!(noted(), Vec::<String>::new());
    button_at(&window, name, PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("열 머리 메뉴"));
    // A right press on a row: the same, and no row's menu.
    let row = beside_menu(
        &window,
        &labelled(&window, "a.txt", AccessibleRole::ListItem).remove(0),
        0.5,
    );
    button_at(&window, row, PointerEventButton::Right);
    assert_eq!(shown_menu(&window), None);
    // A left press on a head: the menu closes, and nothing sorts; the next one sorts.
    head("크기").mock_single_click(PointerEventButton::Right);
    let name = beside_menu(&window, &head("이름"), 0.5);
    button_at(&window, name, PointerEventButton::Left);
    assert_eq!(shown_menu(&window), None);
    assert_eq!(noted(), Vec::<String>::new());
    button_at(&window, name, PointerEventButton::Left);
    assert_eq!(noted(), ["sort 0 0 false"]);
}

/// The 선택 menu shows under its button, from its left edge; a press on the button while it shows
/// only closes it, and so does a right press on a pane (`docs/ux/keyboard.md`, 메뉴 밖을 누르기).
/// 체크박스로 선택 shows its mark from the window's switch.
#[test]
fn the_select_menu_shows_under_its_button_and_a_press_beside_it_only_closes_it() {
    use slint::platform::PointerEventButton;
    let (window, _calls, _models, _tree) = drag_window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let record = calls.clone();
    window.on_row_menu(move |side, i| record.note(format!("row menu {side} {i}")));
    let button = select_button(&window);
    let (at, size) = (button.absolute_position(), button.size());
    button.mock_single_click(PointerEventButton::Left);
    assert_eq!(shown_menu(&window).as_deref(), Some("선택 메뉴"));
    assert!(
        menu_starts_at(
            &window,
            LogicalPosition::new(at.x, at.y + size.height + 4.0)
        ),
        "{:?} under {at:?} {size:?}",
        menu_at(&window)
    );
    assert!(!menu_marked(&window, "체크박스로 선택"));
    // A press on the button: the menu closes and does not open again.
    button.mock_single_click(PointerEventButton::Left);
    assert_eq!(shown_menu(&window), None);
    assert_eq!(calls.take(), Vec::<String>::new());
    // A right press on a row: the menu closes, and that is all.
    button.mock_single_click(PointerEventButton::Left);
    let row = labelled(&window, "x.txt", AccessibleRole::ListItem).remove(0);
    button_at(
        &window,
        beside_menu(&window, &row, 0.5),
        PointerEventButton::Right,
    );
    assert_eq!(shown_menu(&window), None);
    assert_eq!(calls.take(), Vec::<String>::new());
    window.set_checkbox_select(true);
    button.mock_single_click(PointerEventButton::Left);
    assert!(menu_marked(&window, "체크박스로 선택"));
    choose_item(&window, "체크박스로 선택");
    assert_eq!(calls.take(), ["toggle-checkboxes"]);
}

/// [`drop_window`] with Windows' keys, whose tree lists 홈 and 문서 (favorites 0 and 1), the
/// recent folders' head, the recent folder `r1`, and the drives 디스크 and USB; the choices of
/// its menus are noted: `favorite TREE INDEX NAME`, `row TREE ROW NAME` and `blank TREE NAME`.
fn sidebar_window() -> (MainWindow, Calls) {
    let (window, _calls, tree_rows) = drop_window();
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let (state, _places) = favorites_state();
    tree_rows.set_recent(RecentBlock {
        folded: false,
        folders: vec![RecentFolder {
            label: "r1".to_owned(),
            place: "/tmp".to_owned(),
            missing: false,
            selected: false,
        }],
        missing_favorites: std::collections::HashSet::new(),
    });
    tree_rows.sync(state.tree(), state.places());
    let calls = Calls::default();
    let record = calls.clone();
    window.on_favorite_command(move |tree, i, name| {
        record.note(format!("favorite {tree} {i} {name}"));
    });
    let record = calls.clone();
    window.on_row_command(move |tree, i, name| record.note(format!("row {tree} {i} {name}")));
    let record = calls.clone();
    window
        .on_favorites_blank_command(move |tree, name| record.note(format!("blank {tree} {name}")));
    (window, calls)
}

/// The menu of the sidebar's 휴지통 (NAV-16): it opens here or in the other pane, or it is emptied,
/// whatever the panes show. It has no 즐겨찾기에 추가, as its row is no folder.
#[test]
fn the_sidebar_s_trash_has_a_menu_of_its_own() {
    use slint::platform::PointerEventButton;
    let (window, _calls, tree_rows) = drop_window();
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    let (mut state, mut places) = favorites_state();
    let [_, trash] = rf_ui::places::shell_places();
    places.push(trash);
    state.set_places(&places);
    tree_rows.sync(state.tree(), state.places());
    let calls = Calls::default();
    let record = calls.clone();
    window.on_row_command(move |tree, i, name| record.note(format!("row {tree} {i} {name}")));
    let open = format!(
        "열기  ({})",
        window.global::<rf_ui::Shortcuts<'_>>().get_open()
    );
    for (title, name) in [
        (open.as_str(), "open"),
        ("반대 패널에 열기", "open-other"),
        ("휴지통 비우기…  (⇧⌘⌫)", "empty-trash"),
    ] {
        let at = centre_of(&window, "휴지통", AccessibleRole::ListItem);
        button_at(&window, at, PointerEventButton::Right);
        assert_eq!(shown_menu(&window).as_deref(), Some("휴지통 메뉴"));
        assert_eq!(menu_rows(&window).len(), 3);
        choose_item(&window, title);
        // 홈, 문서, 디스크 and USB are over it.
        assert_eq!(calls.take(), [format!("row 0 4 {name}")]);
    }
}

/// The sidebar's menus, which the app draws: a right press on a favorite opens its menu, on a
/// folder that is no favorite (a drive, a recent folder) the menu that makes it one, on the part
/// of the list without rows the menu of the empty part, each where the press was; the head of
/// the recent folders has none. Their choices reach Rust with the tree and the row (or the
/// favorite), and the first favorite does not move up nor the last one down.
#[test]
fn the_sidebar_s_menus_show_where_the_right_press_was_and_say_what_was_chosen() {
    use slint::platform::PointerEventButton;
    let (window, calls) = sidebar_window();
    let right_on = |label: &str| {
        let at = centre_of(&window, label, AccessibleRole::ListItem);
        button_at(&window, at, PointerEventButton::Right);
        at
    };
    let keys = window.global::<rf_ui::Shortcuts<'_>>();

    // A favorite's menu, where the press was. The rows: 홈 0, 문서 1, 최근 폴더 2, r1 3, 디스크 4.
    let at = right_on("문서");
    assert_eq!(shown_menu(&window).as_deref(), Some("즐겨찾기 메뉴"));
    assert!(menu_starts_at(&window, at), "{:?} {at:?}", menu_at(&window));
    press(&window, Key::Escape);
    for (item, call) in [
        (format!("열기  ({})", keys.get_open()), "favorite 0 1 open"),
        ("반대 패널에 열기".to_owned(), "favorite 0 1 open-other"),
        (
            format!("이름 바꾸기  ({})", keys.get_rename()),
            "favorite 0 1 rename",
        ),
        (
            format!("즐겨찾기에서 제거  ({})", keys.get_trash()),
            "favorite 0 1 remove",
        ),
        ("위로".to_owned(), "favorite 0 1 up"),
    ] {
        right_on("문서");
        choose_item(&window, &item);
        assert_eq!(calls.take(), [call], "{item}");
    }
    for (label, item) in [("문서", "아래로"), ("홈", "위로")] {
        right_on(label);
        choose_item(&window, item);
        assert!(window.get_app_menu_shows(), "{label} {item}");
        assert_eq!(calls.take(), Vec::<String>::new(), "{label} {item}");
        press(&window, Key::Escape);
    }
    right_on("홈");
    choose_item(&window, "아래로");
    assert_eq!(calls.take(), ["favorite 0 0 down"]);

    // A folder that is no favorite, and a recent folder: the menu that adds it.
    for (label, call) in [("디스크", "row 0 4 add-this"), ("r1", "row 0 3 add-this")] {
        let at = right_on(label);
        assert_eq!(
            shown_menu(&window).as_deref(),
            Some("사이드바 폴더 메뉴"),
            "{label}"
        );
        assert!(
            menu_starts_at(&window, at),
            "{label}: {:?} {at:?}",
            menu_at(&window)
        );
        choose_item(&window, "이 폴더를 즐겨찾기에 추가");
        assert_eq!(calls.take(), [call], "{label}");
    }
    // The group's head has no menu.
    right_on("최근 폴더");
    assert_eq!(shown_menu(&window), None);
    // The empty part of the list, below its rows.
    let usb = centre_of(&window, "USB", AccessibleRole::ListItem);
    let below = LogicalPosition::new(usb.x, usb.y + 150.0);
    button_at(&window, below, PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("사이드바 메뉴"));
    assert!(
        menu_starts_at(&window, below),
        "{:?} {below:?}",
        menu_at(&window)
    );
    choose_item(&window, "현재 폴더를 즐겨찾기에 추가");
    assert_eq!(calls.take(), ["blank 0 add-current"]);
}

/// A drive that the user takes away has a button at the end of its row, which does what 꺼내기 of the
/// row's menu does, and nothing that a click on the row does; the row's name ends before it. A right
/// press on the button is one on the row. No other row has one.
#[test]
fn a_drive_that_is_taken_away_has_a_button_for_it_in_its_row() {
    use slint::platform::PointerEventButton;
    const LONG: &str = "여행 사진과 영상을 모아 둔 아주 긴 이름의 외장 디스크";

    let (window, _calls, tree_rows) = drop_window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_row_command(move |tree, i, name| record.note(format!("row {tree} {i} {name}")));
    let record = calls.clone();
    window.on_eject_pressed(move |tree, i| record.note(format!("eject {tree} {i}")));
    let record = calls.clone();
    window.on_tree_clicked(move |tree, i| record.note(format!("clicked {tree} {i}")));
    let buttons = || labelled(&window, "꺼내기", AccessibleRole::Button);
    let (mut state, mut places) = favorites_state();
    tree_rows.sync(state.tree(), state.places());
    assert!(buttons().is_empty());
    let name_of = |label: &str| {
        let row = labelled(&window, label, AccessibleRole::ListItem).remove(0);
        let at = centre(&row).y;
        ElementHandle::find_by_element_id(&window, "TreeItem::name")
            .find(|name| (centre(name).y - at).abs() < row.size().height / 2.0)
            .expect("the name of the row")
    };
    let wide = name_of("USB").size().width;

    places[3].label = LONG.to_owned();
    places[3].ejects = Some(DiskId::new("8:1"));
    state.set_places(&places);
    tree_rows.sync(state.tree(), state.places());
    assert_eq!(buttons().len(), 1);
    let button = buttons().remove(0);
    let row = labelled(&window, LONG, AccessibleRole::ListItem).remove(0);
    let end_of = |element: &ElementHandle| element.absolute_position().x + element.size().width;
    assert!(button.absolute_position().y >= row.absolute_position().y);
    assert!(end_of(&button) <= end_of(&row));
    let name = name_of(LONG);
    assert!(name.size().width < wide, "{} {wide}", name.size().width);
    assert!(end_of(&name) <= button.absolute_position().x);

    // Its place in the list: 홈 0, 문서 1, 디스크 2.
    button_at(&window, centre(&button), PointerEventButton::Left);
    assert_eq!(calls.take(), ["eject 0 3"]);
    button.invoke_accessible_default_action();
    assert_eq!(calls.take(), ["eject 0 3"]);
    button_at(&window, centre(&row), PointerEventButton::Left);
    assert_eq!(calls.take(), ["clicked 0 3"]);
    button_at(&window, centre(&button), PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("사이드바 폴더 메뉴"));
    choose_item(&window, "꺼내기");
    assert_eq!(calls.take(), ["row 0 3 eject"]);

    // While it goes the button says so, and a press on it is still one: it is answered.
    tree_rows.set_ejecting(std::slice::from_ref(&places[3].path));
    tree_rows.sync(state.tree(), state.places());
    assert!(buttons().is_empty());
    let going = labelled(&window, "꺼내는 중", AccessibleRole::Button);
    assert_eq!(going.len(), 1);
    button_at(&window, centre(&going[0]), PointerEventButton::Left);
    assert_eq!(calls.take(), ["eject 0 3"]);
    tree_rows.set_ejecting(&[]);
    tree_rows.sync(state.tree(), state.places());
    assert_eq!(buttons().len(), 1);
}

/// The folder picker only chooses: a drive there has no button that takes it out.
#[test]
fn the_picker_s_tree_takes_no_drive_out() {
    let window = window();
    let drive = rf_ui::TreeRow {
        label: "USB".into(),
        is_drive: true,
        ejects: true,
        ..rf_ui::TreeRow::default()
    };
    window.set_pick_view(PickView {
        tree: ModelRc::new(slint::VecModel::from(vec![drive])),
        ..pick_view()
    });
    window.set_dialog(DialogKind::Pick);
    assert_eq!(labelled(&window, "USB", AccessibleRole::ListItem).len(), 1);
    assert!(labelled(&window, "꺼내기", AccessibleRole::Button).is_empty());
}

/// What an empty collection says is read whole in a narrow pane.
#[test]
fn the_text_of_an_empty_collection_takes_the_lines_it_needs() {
    let window = window();
    let (mut state, _places) = favorites_state();
    let mut all = rf_ui::collections::Collections::default();
    all.create("여행").expect("a name");
    state.set_collections(Arc::new(all), None);
    for effect in state.go_to(rf_ui::collections::collection_path("여행")) {
        if let Effect::Load(request) = effect {
            let _ = state.loaded(LoadEvent::Listed {
                generation: request.generation,
                entries: Vec::new(),
            });
        }
    }
    let size = |width: f32| {
        window.window().set_size(LogicalSize::new(width, 700.0));
        window.set_left_pane(PaneModels::default().view(&state.panes()[0], true));
        let text = rf_ui::words::collection_empty();
        let shown = labelled(&window, text, AccessibleRole::Text).remove(0);
        let pane = labelled(&window, "왼쪽 패널", AccessibleRole::Groupbox).remove(0);
        let (left, right) = (shown.absolute_position().x, pane.absolute_position().x);
        assert!(left > right, "it starts in the pane");
        assert!(left + shown.size().width < right + pane.size().width);
        shown.size().height
    };
    let (wide, narrow) = (size(2400.0), size(900.0));
    // Two lines at least; each height is rounded.
    assert!(narrow >= 1.8 * wide, "{narrow} of lines of {wide}");
}

/// The folder of an item shows its end when its column is narrow, which tells two items of one name
/// apart, and from its start when there is room.
#[test]
fn the_folder_of_an_item_shows_its_end_in_a_narrow_column() {
    let window = window();
    window.window().set_size(LogicalSize::new(2400.0, 800.0));
    let (mut state, _places) = favorites_state();
    let mut all = rf_ui::collections::Collections::default();
    all.create("여행").expect("a name");
    // Not in the folder for temporary files, whose own path is long on some systems.
    let temp = std::env::temp_dir();
    let base = temp.ancestors().last().expect("a root");
    let base = base.join("a folder whose name is long, as many are");
    let items: Vec<rf_ui::collections::Kept> = ["one", "two"]
        .map(|folder| rf_ui::collections::Kept {
            path: VPath::local(base.join(folder).join("계약서.txt")).expect("a local path"),
            dir: false,
        })
        .to_vec();
    all.add("여행", items.clone());
    state.set_collections(Arc::new(all), None);
    let effects = state.go_to(rf_ui::collections::collection_path("여행"));
    let request = effects.iter().find_map(|effect| match effect {
        Effect::Load(request) => Some(request.clone()),
        _ => None,
    });
    let _ = state.loaded(LoadEvent::Listed {
        generation: request.expect("a listing").generation,
        entries: items
            .iter()
            .map(|item| {
                let mut row = entry("", EntryKind::File, 1);
                row.name = rf_ui::collections::row_name(&item.path);
                row.label = item.path.file_name().map(std::ffi::OsStr::to_os_string);
                row
            })
            .collect(),
    });
    let mut shown = |width: u32| {
        let _ = state.set_column_width(0, Column::Path, width);
        window.set_left_pane(PaneModels::default().view(&state.panes()[0], true));
        ["one", "two"].map(|folder| {
            let text = base.join(folder).display().to_string();
            let cell = labelled(&window, &text, AccessibleRole::Text).remove(0);
            let head = labelled(&window, "경로", AccessibleRole::Button).remove(0);
            let left = cell.absolute_position().x - head.absolute_position().x;
            (left, left + cell.size().width)
        })
    };
    for (start, end) in shown(120) {
        assert!(start < 0.0, "its start is left out: {start}");
        assert!(
            (60.0..=121.0).contains(&end),
            "its end is in the column: {end}"
        );
    }
    for (start, _) in shown(900) {
        assert!(
            (0.0..20.0).contains(&start),
            "it starts in the column: {start}"
        );
    }
}

/// The sidebar's menus with the collections 여행 and 계약서 between the favorites and the drives.
fn collections_window() -> (MainWindow, Calls) {
    let (window, calls) = sidebar_window();
    let (mut state, _places) = favorites_state();
    let mut all = rf_ui::collections::Collections::default();
    for name in ["여행", "계약서"] {
        all.create(name).expect("a name");
    }
    state.set_collections(Arc::new(all), None);
    let rows = Rc::new(TreeRows::default());
    rows.sync(state.tree(), state.places());
    window.set_tree(ModelRc::from(rows));
    (window, calls)
}

/// The collections have a head and an icon of their own between the favorites and the drives, no
/// chevron, and a menu that opens, renames and removes one.
#[test]
fn the_sidebar_lists_the_collections_with_their_menu() {
    use slint::platform::PointerEventButton;
    let (window, calls) = collections_window();
    let at = |label: &str, role| centre_of(&window, label, role).y;
    let rows = ["문서", "여행", "계약서", "디스크"].map(|row| at(row, AccessibleRole::ListItem));
    assert!(rows.is_sorted(), "{rows:?}");
    let head = at("모음", AccessibleRole::Text);
    assert!(rows[0] < head && head < rows[1], "{head} in {rows:?}");
    assert_eq!(labelled(&window, "모음", AccessibleRole::Text).len(), 1);
    let row = labelled(&window, "여행", AccessibleRole::ListItem).remove(0);
    assert_eq!(row.accessible_expandable(), Some(false));
    let shown = Model::row_data(&window.get_tree(), 2).expect("a row");
    assert_eq!(
        (shown.label.as_str(), shown.icon.as_str()),
        ("여행", "collection")
    );

    let keys = window.global::<rf_ui::Shortcuts<'_>>();
    for (item, name) in [
        (format!("열기  ({})", keys.get_open()), "open"),
        ("반대 패널에 열기".to_owned(), "open-other"),
        (format!("이름 바꾸기  ({})", keys.get_rename()), "rename"),
        (format!("모음 지우기…  ({})", keys.get_trash()), "remove"),
    ] {
        let press_at = centre_of(&window, "계약서", AccessibleRole::ListItem);
        button_at(&window, press_at, PointerEventButton::Right);
        assert_eq!(shown_menu(&window).as_deref(), Some("모음 메뉴"));
        assert!(menu_starts_at(&window, press_at));
        choose_item(&window, &item);
        assert_eq!(calls.take(), [format!("row 0 3 {name}")], "{item}");
    }
    // The keys open it by its row.
    window.invoke_show_folder_menu(0, 2);
    assert_eq!(shown_menu(&window).as_deref(), Some("모음 메뉴"));
    choose_item(&window, "반대 패널에 열기");
    assert_eq!(calls.take(), ["row 0 2 open-other"]);
}

/// The labels and tags that are used have a head of their own before the drives, which folds them, and show
/// their colors. Their menu opens one, renames it, and takes it off all items.
#[test]
fn the_sidebar_lists_the_labels_and_tags_with_their_menu() {
    use slint::platform::PointerEventButton;
    let (window, calls) = sidebar_window();
    let (mut state, _places) = favorites_state();
    let mut all = Stickers::default();
    for (name, label, tag) in [
        ("1", Some(Label::Blue), None),
        ("2", Some(Label::Red), Some("여행")),
    ] {
        let targets = Targets {
            folder: VPath::local(std::env::temp_dir().join("worn")).expect("a local path"),
            names: vec![(name.into(), false)],
        };
        let change = Change {
            label: label.map_or(LabelChange::Keep, LabelChange::Give),
            add: tag
                .map(|text| StickerTag::new(text).expect("a tag"))
                .into_iter()
                .collect(),
            drop: Vec::new(),
        };
        all.change(&[targets], &change);
    }
    state.set_stickers(Arc::new(all));
    let rows = Rc::new(TreeRows::default());
    let show = |state: &AppState| {
        rows.set_worn_head(state.has_worn().then(|| state.worn_folded()));
        rows.sync(state.tree(), state.places());
    };
    show(&state);
    window.set_tree(ModelRc::from(Rc::clone(&rows)));

    let at = |label: &str, role| centre_of(&window, label, role).y;
    let shown =
        ["문서", "빨강", "파랑", "여행", "디스크"].map(|row| at(row, AccessibleRole::ListItem));
    assert!(shown.is_sorted(), "{shown:?}");
    let head = labelled(&window, "라벨과 태그", AccessibleRole::ListItem).remove(0);
    let head_at = at("라벨과 태그", AccessibleRole::ListItem);
    assert!(
        shown[0] < head_at && head_at < shown[1],
        "{head_at} in {shown:?}"
    );
    assert_eq!(head.accessible_expanded(), Some(true));
    // A label shows its color, and a tag the icon of tags.
    for (label, squares) in [("빨강", 1), ("파랑", 1), ("여행", 0)] {
        let row = labelled(&window, label, AccessibleRole::ListItem).remove(0);
        let found = row.query_descendants().match_type_name("LabelSquare");
        assert_eq!(found.find_all().len(), squares, "{label}");
    }

    let keys = window.global::<rf_ui::Shortcuts<'_>>();
    let row = (0..rows.row_count()).find(|row| rows.row_data(*row).expect("a row").label == "여행");
    let row = row.expect("the row of the tag");
    for (item, name) in [
        (format!("열기  ({})", keys.get_open()), "open"),
        ("반대 패널에 열기".to_owned(), "open-other"),
        (format!("이름 바꾸기  ({})", keys.get_rename()), "rename"),
        (format!("모두에서 떼기…  ({})", keys.get_trash()), "remove"),
    ] {
        let press_at = centre_of(&window, "여행", AccessibleRole::ListItem);
        button_at(&window, press_at, PointerEventButton::Right);
        assert_eq!(shown_menu(&window).as_deref(), Some("라벨과 태그 메뉴"));
        choose_item(&window, &item);
        assert_eq!(calls.take(), [format!("row 0 {row} {name}")], "{item}");
    }

    // Folded, only the head is left, for the screen readers too.
    state.toggle_worn_fold();
    show(&state);
    assert!(labelled(&window, "빨강", AccessibleRole::ListItem).is_empty());
    let head = labelled(&window, "라벨과 태그", AccessibleRole::ListItem).remove(0);
    assert_eq!(head.accessible_expanded(), Some(false));
    // Without any there is no head.
    state.set_stickers(Arc::new(Stickers::default()));
    show(&state);
    assert!(labelled(&window, "라벨과 태그", AccessibleRole::ListItem).is_empty());
}

/// The keys open a favorite's menu by its row, at the left of the list, and the menu of the
/// sidebar's empty part at its top left, as the menus Slint drew from the keys did.
#[test]
fn the_keys_open_a_favorite_s_menu_by_its_row_and_the_empty_part_s_at_the_top() {
    let (window, calls) = sidebar_window();
    let list = labelled(&window, "폴더 트리", AccessibleRole::List)
        .into_iter()
        .find(|list| list.size().width > 0.0)
        .expect("the tree's list");
    let left = list.absolute_position().x - 1.0 + 24.0;
    window.invoke_show_favorite_menu(0, 1, 1);
    assert_eq!(shown_menu(&window).as_deref(), Some("즐겨찾기 메뉴"));
    // By the row as far as the list tells (by the rows' average height), inside the list.
    let (top, bottom) = (
        list.absolute_position().y,
        list.absolute_position().y + list.size().height,
    );
    let at = menu_at(&window);
    assert!((at.x - left).abs() < 0.5, "{at:?}");
    assert!(at.y >= top && at.y <= bottom, "{at:?} in {top}..{bottom}");
    choose_item(&window, "위로");
    assert_eq!(calls.take(), ["favorite 0 1 up"]);
    window.invoke_show_favorites_blank_menu(0);
    assert_eq!(shown_menu(&window).as_deref(), Some("사이드바 메뉴"));
    let at = menu_at(&window);
    assert!((at.x - left).abs() < 0.5, "{at:?}");
    assert!((at.y - (top - 8.0 + 24.0)).abs() < 0.5, "{at:?}");
    press(&window, Key::Escape);
}

/// A press beside a menu of the sidebar only closes it (`docs/ux/keyboard.md`, 메뉴 밖을
/// 누르기): a right press on another favorite or on a pane's row opens nothing, a left press on
/// a row of the tree shows no folder.
#[test]
fn a_press_beside_a_sidebar_menu_only_closes_it() {
    use slint::platform::PointerEventButton;
    let (window, drags, _tree) = drop_window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tree_clicked(move |tree, i| record.note(format!("clicked {tree} {i}")));
    let record = calls.clone();
    window.on_row_menu(move |side, i| record.note(format!("row menu {side} {i}")));
    let row = |label: &str| labelled(&window, label, AccessibleRole::ListItem).remove(0);
    row("홈").mock_single_click(PointerEventButton::Right);
    assert_eq!(shown_menu(&window).as_deref(), Some("즐겨찾기 메뉴"));
    for (label, button) in [
        ("문서", PointerEventButton::Right),
        ("x.txt", PointerEventButton::Right),
        ("디스크", PointerEventButton::Left),
    ] {
        button_at(&window, beside_menu(&window, &row(label), 0.5), button);
        assert_eq!(shown_menu(&window), None, "{label}");
        assert_eq!(calls.take(), Vec::<String>::new(), "{label}");
        assert_eq!(
            drags.rows.borrow_mut().drain(..).collect::<Vec<_>>(),
            Vec::<(&str, i32, i32)>::new(),
            "{label}"
        );
        row("홈").mock_single_click(PointerEventButton::Right);
    }
    press(&window, Key::Escape);
}

/// A left or a middle press on the part of the sidebar's list that is no row (a group's head,
/// the room under the rows) gives the keys to the panes, as a click on a row does, and as it
/// did when the menu of the empty part was Slint's (which took the right press alone, and left
/// the others to the window's keys): F6 gives the tree the keys, and after the press ↓ is the
/// panes' (it moves the list's cursor), not the tree's. No menu opens.
#[test]
fn a_left_or_middle_press_on_the_sidebar_s_empty_part_gives_the_keys_to_the_panes() {
    use slint::platform::PointerEventButton;
    let (window, _calls) = sidebar_window();
    let keys = Calls::default();
    // F6 gives the tree the keys, as Rust does with it (`focus-tree`).
    let f6 = special(Key::F6);
    let weak = window.as_weak();
    let record = keys.clone();
    window.on_key(move |text, _, _, _, _, _| {
        if text == f6.as_str() {
            if let Some(window) = weak.upgrade() {
                window.invoke_focus_tree(0);
            }
        } else {
            record.note("panes");
        }
        true
    });
    let record = keys.clone();
    window.on_tree_key(move |_, _, _, _, _, _| {
        record.note("tree");
        true
    });
    let list = labelled(&window, "폴더 트리", AccessibleRole::List)
        .into_iter()
        .find(|list| list.size().width > 0.0)
        .expect("the tree's list");
    let (top, bottom) = (
        list.absolute_position().y,
        list.absolute_position().y + list.size().height,
    );
    // The head of the favorites, in that list.
    let head = labelled(&window, "즐겨찾기", AccessibleRole::Text)
        .into_iter()
        .map(|text| centre(&text))
        .find(|at| at.y > top && at.y < bottom)
        .expect("the favorites' head");
    let usb = centre_of(&window, "USB", AccessibleRole::ListItem);
    let below = LogicalPosition::new(usb.x, usb.y + 150.0);
    for (place, at) in [("head", head), ("below", below)] {
        for button in [PointerEventButton::Left, PointerEventButton::Middle] {
            press(&window, Key::F6);
            press(&window, Key::DownArrow);
            assert_eq!(keys.take(), ["tree"], "{place} {button:?}");
            button_at(&window, at, button);
            assert_eq!(shown_menu(&window), None, "{place} {button:?}");
            press(&window, Key::DownArrow);
            assert_eq!(keys.take(), ["panes"], "{place} {button:?}");
        }
    }
}

/// The left pane's column heads in `words`' language, as Rust would give them (the tests keep
/// Rust's own words Korean).
fn heads_in(window: &MainWindow, words: &Localizer) {
    let key_of = |id: i32| match id {
        1 => "column-size",
        2 => "column-modified",
        3 => "column-kind",
        4 => "column-created",
        5 => "column-extension",
        6 => "column-attributes",
        7 => "column-accessed",
        8 => "column-path",
        9 => "column-original",
        10 => "column-deleted",
        11 => "column-dimensions",
        12 => "column-taken",
        13 => "column-length",
        14 => "column-artist",
        15 => "column-album",
        16 => "column-pages",
        17 => "column-label",
        18 => "column-tags",
        _ => "column-name",
    };
    let worded = |mut view: PaneView| {
        let columns: Vec<rf_ui::ColumnView> = view
            .columns
            .iter()
            .map(|mut column| {
                column.title = words.text(key_of(column.id), &[]).into();
                column
            })
            .collect();
        view.columns = ModelRc::new(slint::VecModel::from(columns));
        view
    };
    window.set_left_pane(worded(window.get_left_pane()));
    window.set_right_pane(worded(window.get_right_pane()));
}

/// The window of the fit tests of the panes' and the sidebar's menus: the sidebar's places and
/// recent folders, both panes in 자세히 with every column shown, 900x560 at the largest look
/// (넉넉하게, 130 %).
fn largest_look_window() -> MainWindow {
    let (window, _calls, tree_rows) = drop_window();
    let (mut state, mut places) = favorites_state();
    let [_, trash] = rf_ui::places::shell_places();
    places.push(trash);
    state.set_places(&places);
    let mut all = rf_ui::collections::Collections::default();
    all.create("여행").expect("a name");
    state.set_collections(Arc::new(all), None);
    tree_rows.set_recent(RecentBlock {
        folded: false,
        folders: vec![RecentFolder {
            label: "r1".to_owned(),
            place: "/tmp".to_owned(),
            missing: false,
            selected: false,
        }],
        missing_favorites: std::collections::HashSet::new(),
    });
    tree_rows.sync(state.tree(), state.places());
    let mut pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("x.txt", EntryKind::File, 10),
    ]);
    pane.active_tab_mut().set_view(FolderView {
        columns: Column::OPTIONAL.into_iter().map(ShownColumn::new).collect(),
        ..FolderView::default()
    });
    window.set_left_pane(PaneModels::default().view(&pane, true));
    window.set_right_pane(PaneModels::default().view(&pane, false));
    ui_bridge::show_shortcuts(&window, Os::Windows);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_density(2);
    window.set_font_scale(130);
    slint::platform::update_timers_and_animations();
    window
}

/// The menus of a tab, of the heads, of 선택 and of the sidebar fit the 900x560 window at the
/// largest look (넉넉하게, 130 %) in Korean and in English, whose words are longer (I18N-01), as the
/// menus of a list do (`menus_fit`), with every column shown: each inside the window, side by
/// side narrower than it; the heads' menu with its 열 순서 ▸ and a column's moves open.
#[test]
fn the_menus_of_the_panes_and_the_sidebar_fit_the_smallest_window_in_both_languages() {
    use slint::platform::PointerEventButton;
    let window = largest_look_window();
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        heads_in(&window, &words);
        slint::platform::update_timers_and_animations();
        let say = |key: &str| words.text(key, &[]);
        let right_on = |element: &ElementHandle| {
            button_at(&window, centre(element), PointerEventButton::Right);
        };
        let fits = |menu: &str, name: &str, count: usize| {
            assert_eq!(shown_menu(&window), Some(say(name)), "{lang:?} {menu}");
            menus_fit(&window, &format!("{lang:?} {menu}"), count);
        };
        // The heads' menu, and its 열 순서 ▸ and the last column's moves.
        right_on(&labelled(&window, &say("column-name"), AccessibleRole::Button)[0]);
        key_to_item(&window, &say("view-fit-columns"));
        fits("the heads' menu", "head-menu-name", 1);
        key_to_item(&window, &say("view-column-order"));
        press(&window, Key::RightArrow);
        fits("열 순서", "head-menu-name", 2);
        key_to_item(&window, &say("column-accessed"));
        press(&window, Key::RightArrow);
        fits("a column's moves", "head-menu-name", 3);
        for _ in 0..3 {
            press(&window, Key::Escape);
        }
        // A tab's menu.
        right_on(&labelled(&window, "listed", AccessibleRole::Tab).remove(0));
        fits("the tab menu", "tab-menu-name", 1);
        press(&window, Key::Escape);
        // The 선택 menu.
        labelled(&window, &say("toolbar-select"), AccessibleRole::Button)
            .pop()
            .expect("선택")
            .mock_single_click(PointerEventButton::Left);
        key_to_item(&window, &say("select-checkboxes"));
        fits("the 선택 menu", "select-menu-name", 1);
        press(&window, Key::Escape);
        // The sidebar's: a favorite's, a folder's, the empty part's.
        for (label, name) in [
            ("문서", "favorite-menu-name"),
            ("여행", "collection-menu-name"),
            ("USB", "sidebar-folder-menu-name"),
            ("휴지통", "trash-menu-name"),
        ] {
            right_on(&labelled(&window, label, AccessibleRole::ListItem).remove(0));
            fits(label, name, 1);
            press(&window, Key::Escape);
        }
        let usb = centre_of(&window, "USB", AccessibleRole::ListItem);
        button_at(
            &window,
            LogicalPosition::new(usb.x, usb.y + 100.0),
            PointerEventButton::Right,
        );
        fits("the sidebar's empty part", "sidebar-menu-name", 1);
        press(&window, Key::Escape);
    }
}

/// The heads' menu at the right pane's heads, by the window's right edge (on the last head that
/// shows there), fits the 900x560 window at the largest look in Korean and in English: the menu
/// ends where the press was, and its 열 순서 ▸ and a column's moves open to the left of the panel
/// they come from (the moves too, though the right of 열 순서 has room: they do not fall back over
/// the menu), all inside the window.
#[test]
fn the_heads_menu_by_the_right_edge_opens_its_sub_menus_leftwards_inside_the_smallest_window() {
    use slint::platform::PointerEventButton;
    let window = largest_look_window();
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        heads_in(&window, &words);
        slint::platform::update_timers_and_animations();
        let say = |key: &str| words.text(key, &[]);
        // The right pane's heads: the row of the name's head furthest right.
        let name = labelled(&window, &say("column-name"), AccessibleRole::Button)
            .iter()
            .map(centre)
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("the right pane's heads");
        let at = LogicalPosition::new(900.0 - 24.0, name.y);
        button_at(&window, at, PointerEventButton::Right);
        assert_eq!(shown_menu(&window), Some(say("head-menu-name")), "{lang:?}");
        key_to_item(&window, &say("view-column-order"));
        press(&window, Key::RightArrow);
        key_to_item(&window, &say("column-accessed"));
        press(&window, Key::RightArrow);
        menus_fit(&window, &format!("{lang:?} the right pane's heads"), 3);
        let panels = menu_panels(&window);
        let right = |panel: &ElementHandle| panel.absolute_position().x + panel.size().width;
        assert!(
            (right(&panels[0]) - at.x).abs() < 0.5,
            "{lang:?}: the menu ends at {} for a press at {}",
            right(&panels[0]),
            at.x
        );
        for pair in panels.windows(2) {
            assert!(
                right(&pair[1]) <= pair[0].absolute_position().x + 2.5,
                "{lang:?}: a sub-menu {}..{} beside its panel from {}",
                pair[1].absolute_position().x,
                right(&pair[1]),
                pair[0].absolute_position().x
            );
        }
        for _ in 0..3 {
            press(&window, Key::Escape);
        }
    }
}

#[test]
fn a_cut_item_tells_screen_readers_in_every_view() {
    let (window, _calls, models, _tree) = drag_window();
    let described = |name: &str| {
        labelled(&window, name, AccessibleRole::ListItem)
            .remove(0)
            .accessible_description()
            .map(|text| text.to_string())
    };
    models[0].set_cut(std::collections::HashSet::from([std::ffi::OsString::from(
        "x.txt",
    )]));
    for mode in [ViewMode::Details, ViewMode::List, ViewMode::LargeIcons] {
        left_in(&window, &models, mode);
        assert_eq!(
            described("x.txt").as_deref(),
            Some("잘라낸 항목"),
            "{mode:?}"
        );
        assert_eq!(described("docs").as_deref(), Some(""), "{mode:?}");
    }
    models[0].set_cut(std::collections::HashSet::new());
    left_in(&window, &models, ViewMode::Details);
    assert_eq!(described("x.txt").as_deref(), Some(""));
}

/// A name whose Hangul letters are split looks as any other: a tag beside it, or on the picture of a
/// larger icon, tells it, and so do screen readers.
#[test]
fn a_missing_item_is_marked() {
    let window = window();
    let models = PaneModels::default();
    let missing = |name: &str, why: Missing| {
        let mut entry = entry(name, EntryKind::File, 0);
        entry.missing = Some(why);
        entry
    };
    let mut pane = listed_pane(vec![
        entry("a.txt", EntryKind::File, 10),
        missing("gone.txt", Missing::Gone),
        missing("offline.txt", Missing::Offline),
    ]);
    let says = [
        ("a.txt", ""),
        ("gone.txt", "원래 자리에 없는 항목"),
        ("offline.txt", "드라이브가 연결되지 않은 항목"),
    ];
    let row = |name: &str| labelled(&window, name, AccessibleRole::ListItem).remove(0);
    for mode in [ViewMode::Details, ViewMode::Tiles, ViewMode::LargeIcons] {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        for (name, said) in says {
            assert_eq!(
                row(name).accessible_description().unwrap_or_default(),
                said,
                "{name} in {mode:?}"
            );
            let tags = tags_in(&window, name).len();
            assert_eq!(tags, usize::from(!said.is_empty()), "{name} in {mode:?}");
            // It shows dimmed.
            let text = labelled(&window, name, AccessibleRole::Text).remove(0);
            let is_dimmed = text.computed_opacity() < 1.0;
            assert_eq!(is_dimmed, !said.is_empty(), "{name} in {mode:?}");
        }
    }
}

/// Top, left, right and bottom.
fn edges(element: &ElementHandle) -> (f32, f32, f32, f32) {
    let (at, size) = (element.absolute_position(), element.size());
    (at.y, at.x, at.x + size.width, at.y + size.height)
}

/// Where the tags are that show in the row or tile of the item `name`.
fn tags_in(window: &MainWindow, name: &str) -> Vec<(f32, f32, f32, f32)> {
    parts_in(window, name, "RowTag")
}

/// Where the parts of the type `part` are that show in the row or tile of the item `name`.
fn parts_in(window: &MainWindow, name: &str, part: &str) -> Vec<(f32, f32, f32, f32)> {
    let row = labelled(window, name, AccessibleRole::ListItem).remove(0);
    let (top, left, right, bottom) = edges(&row);
    ElementHandle::find_by_element_type_name(window, part)
        .filter(|tag| tag.computed_opacity() > 0.0 && tag.size().width > 0.0)
        .map(|tag| edges(&tag))
        .filter(|tag| tag.0 >= top && tag.3 <= bottom && tag.1 >= left && tag.2 <= right)
        .collect()
}

#[test]
fn a_split_name_is_marked() {
    let window = window();
    let models = PaneModels::default();
    let split = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{1173}\u{11af}.txt".to_owned();
    let long = format!("{}{split}", "a long name ".repeat(20));
    let mut pane = listed_pane(vec![
        entry(&split, EntryKind::File, 10),
        entry("한글.txt", EntryKind::File, 10),
        entry(&long, EntryKind::File, 10),
    ]);
    let row = |name: &str| labelled(&window, name, AccessibleRole::ListItem).remove(0);
    let described = |name: &str| row(name).accessible_description().unwrap_or_default();
    let modes = [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::SmallIcons,
        ViewMode::Tiles,
        ViewMode::LargeIcons,
        ViewMode::thumbnails(MIN_THUMB_SIZE),
    ];
    for mode in modes {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        for marks in [true, false] {
            models.set_mark_split_names(marks);
            window.set_left_pane(models.view(&pane, true));
            for name in [&split, &long] {
                let tags = tags_in(&window, name);
                assert_eq!(tags.len(), usize::from(marks), "{name} in {mode:?}");
                let text = labelled(&window, name, AccessibleRole::Text).remove(0);
                let text = edges(&text);
                for tag in tags {
                    let beside = tag.1 >= text.2 || tag.3 <= text.0;
                    assert!(beside, "{tag:?} on {text:?} in {mode:?}");
                }
                let says = if marks {
                    "자모가 풀어진 이름"
                } else {
                    ""
                };
                assert_eq!(described(name), says, "{mode:?}");
            }
            assert_eq!(tags_in(&window, "한글.txt"), [], "{mode:?}");
            assert_eq!(described("한글.txt"), "", "{mode:?}");
        }
    }
    // One that was cut tells both.
    models.set_mark_split_names(true);
    models.set_cut(std::collections::HashSet::from([split.clone().into()]));
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(described(&split), "잘라낸 항목, 자모가 풀어진 이름");
}

/// A file of a cloud drive shows where its content is, beside its name and without covering it, however
/// long the name is (NAV-17).
#[test]
fn a_file_in_the_cloud_is_marked() {
    let window = window();
    let models = PaneModels::default();
    let of = |name: &str, cloud: Option<Cloud>| {
        let mut entry = entry(name, EntryKind::File, 10);
        entry.cloud = cloud;
        entry
    };
    let long = format!("{}.txt", "a long name ".repeat(20));
    let split = "\u{1112}\u{1161}\u{11ab}.txt";
    let says = [
        ("online.txt", Some(Cloud::Online), "온라인 전용"),
        ("local.txt", Some(Cloud::Local), "이 컴퓨터에 있음"),
        ("kept.txt", Some(Cloud::Kept), "이 컴퓨터에 항상 유지"),
        (&long, Some(Cloud::Online), "온라인 전용"),
        (
            split,
            Some(Cloud::Local),
            "자모가 풀어진 이름, 이 컴퓨터에 있음",
        ),
        ("plain.txt", None, ""),
    ];
    let mut pane = listed_pane(
        says.iter()
            .map(|(name, cloud, _)| of(name, *cloud))
            .collect(),
    );
    let modes = [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::SmallIcons,
        ViewMode::Tiles,
        ViewMode::LargeIcons,
        ViewMode::thumbnails(MIN_THUMB_SIZE),
    ];
    models.set_mark_split_names(true);
    for mode in modes {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        for (name, cloud, said) in says {
            let row = labelled(&window, name, AccessibleRole::ListItem).remove(0);
            let described = row.accessible_description().unwrap_or_default();
            assert_eq!(described, said, "{name} in {mode:?}");
            let marks = parts_in(&window, name, "CloudMark");
            let expected = usize::from(cloud.is_some());
            assert_eq!(marks.len(), expected, "{name} in {mode:?}");
            let text = labelled(&window, name, AccessibleRole::Text).remove(0);
            let text = edges(&text);
            let tags = tags_in(&window, name);
            for mark in &marks {
                let is_beside = |other: &(f32, f32, f32, f32)| {
                    mark.1 >= other.2 || mark.2 <= other.1 || mark.3 <= other.0
                };
                assert!(is_beside(&text), "{mark:?} on {text:?} in {mode:?}");
                assert!(tags.iter().all(is_beside), "{tags:?} on {mark:?}, {mode:?}");
            }
        }
    }
}

fn tags_with_and_without_a_color() -> [Tag; 5] {
    [
        ("빨강", TagColor::Red),
        ("여행", TagColor::None),
        ("일", TagColor::Blue),
        ("집", TagColor::Yellow),
        ("책", TagColor::Gray),
    ]
    .map(|(name, color)| Tag {
        name: name.into(),
        color,
    })
}

/// The dots of the tags that Finder gave an item follow its name, before the mark of its cloud drive
/// and its tag, and cover none of them (MACX-04).
#[test]
fn the_tags_of_finder_are_dots_beside_the_name() {
    let window = window();
    let models = PaneModels::default();
    models.set_mark_split_names(true);
    let split = "\u{1112}\u{1161}\u{11ab}.txt";
    let long = format!("{}.txt", "a long name ".repeat(20));
    let four = tags_with_and_without_a_color();
    let says = [
        ("one.txt", &four[..1], 1, "태그: 빨강"),
        // One without a color has no dot, and is told all the same.
        ("plain.txt", &four[1..2], 0, "태그: 여행"),
        // Three at most.
        (long.as_str(), &four[..], 3, "태그: 빨강, 여행, 일, 집, 책"),
        (
            split,
            &four[2..4],
            2,
            "자모가 풀어진 이름, 이 컴퓨터에 있음, 태그: 일, 집",
        ),
        ("none.txt", &four[..0], 0, ""),
    ];
    let rows: Vec<Entry> = says
        .iter()
        .map(|(name, ..)| {
            let mut entry = entry(name, EntryKind::File, 10);
            entry.cloud = (*name == split).then_some(Cloud::Local);
            entry
        })
        .collect();
    let told: Vec<Told> = rows
        .iter()
        .zip(&says)
        .map(|(row, (_, tags, ..))| Told {
            name: row.name.clone(),
            stamp: Stamp::of(row),
            facts: Arc::new(Facts {
                tags: tags.to_vec().into(),
                ..Facts::default()
            }),
        })
        .collect();
    let mut pane = listed_pane(rows);
    let generation = pane.active_tab().generation();
    window.set_left_pane(models.view(&pane, true));
    assert!(pane.active_tab_mut().learn_tags(generation, told));
    let modes = [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::SmallIcons,
        ViewMode::Tiles,
        ViewMode::LargeIcons,
        ViewMode::thumbnails(MIN_THUMB_SIZE),
    ];
    for mode in modes {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        for (name, _, count, said) in says {
            let row = labelled(&window, name, AccessibleRole::ListItem).remove(0);
            let described = row.accessible_description().unwrap_or_default();
            assert_eq!(described, said, "{name} in {mode:?}");
            let dots = parts_in(&window, name, "TagDot");
            assert_eq!(dots.len(), count, "{name} in {mode:?}");
            let text = labelled(&window, name, AccessibleRole::Text).remove(0);
            let text = edges(&text);
            let mut others = parts_in(&window, name, "CloudMark");
            others.extend(tags_in(&window, name));
            for (at, dot) in dots.iter().enumerate() {
                let is_beside = |other: &(f32, f32, f32, f32)| {
                    dot.1 >= other.2 || dot.2 <= other.1 || dot.3 <= other.0
                };
                assert!(is_beside(&text), "{dot:?} on {text:?} in {mode:?}");
                assert!(others.iter().all(|other| dot.2 <= other.1), "{mode:?}");
                assert!(dots[..at].iter().all(|other| other.2 <= dot.1), "{mode:?}");
            }
        }
    }
    // A column without room for a name and its marks shows the name, and still tells of them.
    pane.active_tab_mut().set_view(FolderView::default());
    window.set_checkbox_select(true);
    window.window().set_size(LogicalSize::new(640.0, 500.0));
    window.set_left_pane(models.view(&pane, true));
    let mut without = 0;
    for (name, _, count, said) in says {
        let row = labelled(&window, name, AccessibleRole::ListItem).remove(0);
        assert_eq!(row.accessible_description().unwrap_or_default(), said);
        let text = edges(&labelled(&window, name, AccessibleRole::Text).remove(0));
        assert!(text.2 - text.1 >= 20.0, "{name} in {text:?}");
        let dots = parts_in(&window, name, "TagDot");
        assert!(dots.is_empty() || dots.len() == count, "{name}");
        assert!(dots.iter().all(|dot| dot.1 >= text.2), "{name}");
        without += usize::from(dots.len() < count);
    }
    assert!(without > 0, "the column is narrow");
}

/// A file of a list, the label and the tags it has, and whether it is chosen.
type WornFile<'a> = (&'a str, Option<Label>, &'a [&'a str], bool);

/// Every view of a list and of its icons.
fn every_view() -> [ViewMode; 6] {
    [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::SmallIcons,
        ViewMode::Tiles,
        ViewMode::LargeIcons,
        ViewMode::thumbnails(MIN_THUMB_SIZE),
    ]
}

/// A state whose left pane lists `files`, which wear what is said there.
fn wearing(files: &[WornFile<'_>]) -> AppState {
    wearing_in(files, None)
}

/// The same, where the cloud drive that the files are in says `cloud` of each.
fn wearing_in(files: &[WornFile<'_>], cloud: Option<Cloud>) -> AppState {
    let at = |name: &str| VPath::local(std::env::temp_dir().join(name)).expect("a local path");
    let (mut state, effects) = AppState::new(at("worn"), at("worn-right"), None);
    for effect in &effects {
        let Effect::Load(request) = effect else {
            continue;
        };
        let is_left = request.path == at("worn");
        let files = files.iter().filter(|_| is_left);
        state.loaded(LoadEvent::Listed {
            generation: request.generation,
            entries: files
                .map(|(name, ..)| {
                    let mut entry = entry(name, EntryKind::File, 10);
                    entry.cloud = cloud;
                    entry
                })
                .collect(),
        });
    }
    let mut all = Stickers::default();
    for (name, label, tags, _) in files {
        let targets = Targets {
            folder: at("worn"),
            names: vec![((*name).into(), false)],
        };
        let change = Change {
            label: label.map_or(LabelChange::Keep, LabelChange::Give),
            add: tags
                .iter()
                .map(|text| StickerTag::new(text).expect("a tag"))
                .collect(),
            drop: Vec::new(),
        };
        all.change(&[targets], &change);
    }
    state.set_stickers(Arc::new(all));
    state.settle_views(&mut Vec::new());
    for (name, _, _, chosen) in files {
        let rows = state.panes()[0].active_tab().visible();
        let row = rows.iter().position(|row| row.name == *name);
        if *chosen {
            state.click_row(0, row.expect("its row"), true, false);
        }
    }
    state
}

/// `window` shows the left pane of `state` in `mode`.
fn show_worn(window: &MainWindow, models: &PaneModels, state: &mut AppState, mode: ViewMode) {
    state.set_view_mode(0, mode);
    window.set_left_pane(models.view(&state.panes()[0], true));
}

/// Whether two edges are at one place.
fn same(one: f32, other: f32) -> bool {
    (one - other).abs() < 0.01
}

/// The color of a label lies behind the name, a little wider than it, and its square stands beside it; the
/// row, and the place where its name starts, are those of a row without (META-01). A row without a label has
/// none of these elements: they cost nothing where nobody uses labels.
#[test]
fn a_label_lies_behind_the_name_and_beside_it() {
    let window = window();
    let models = PaneModels::default();
    let files: [WornFile<'_>; 4] = [
        ("red.txt", Some(Label::Red), &[], false),
        ("both.txt", Some(Label::Blue), &["여행"], false),
        ("tagged.txt", None, &["여행"], false),
        ("plain.txt", None, &[], false),
    ];
    let mut without = wearing(&files.map(|(name, ..)| (name, None, &[][..], false)));
    let mut with = wearing(&files);
    let count = |part: &str| ElementHandle::find_by_element_type_name(&window, part).count();
    let names = files.map(|(name, ..)| name);
    let places = |names: &[&str]| -> Vec<_> {
        let edges_of = |name: &&str, role| edges(&labelled(&window, name, role).remove(0));
        names
            .iter()
            .map(|name| {
                let row = edges_of(name, AccessibleRole::ListItem);
                (row, edges_of(name, AccessibleRole::Text))
            })
            .collect()
    };
    for theme in [
        theme::Builtin::Light,
        theme::Builtin::Dark,
        theme::Builtin::Aurora,
    ] {
        ui_bridge::show_theme(&window, &theme.tokens());
        for mode in every_view() {
            let what = format!("{theme:?} {mode:?}");
            show_worn(&window, &models, &mut without, mode);
            for part in ["NameStain", "LabelSquare", "RowMarks"] {
                assert_eq!(count(part), 0, "{part} in {what}");
            }
            let before = places(&names);
            show_worn(&window, &models, &mut with, mode);
            assert_eq!((count("NameStain"), count("LabelSquare")), (2, 2), "{what}");
            for ((row, text), (row_was, text_was)) in places(&names).iter().zip(&before) {
                assert_eq!(row, row_was, "{what}");
                assert!(same(text.0, text_was.0), "{text:?} {text_was:?} {what}");
                assert!(same(text.1, text_was.1), "{text:?} {text_was:?} {what}");
                assert!(same(text.3, text_was.3), "{text:?} {text_was:?} {what}");
            }
            for name in ["red.txt", "both.txt"] {
                let text = edges(&labelled(&window, name, AccessibleRole::Text).remove(0));
                let [stain] = parts_in(&window, name, "NameStain")[..] else {
                    panic!("one color behind {name} in {what}");
                };
                assert!(stain.1 < stain.2, "{stain:?} {what}");
                assert!(stain.0 <= text.3 && stain.3 >= text.0, "{stain:?} {text:?}");
                let [square] = parts_in(&window, name, "LabelSquare")[..] else {
                    panic!("one square beside {name} in {what}");
                };
                let beside = square.1 >= stain.2 || square.3 <= stain.0;
                assert!(beside, "{square:?} on {stain:?} in {what}");
                assert!(same(square.2 - square.1, 10.0), "{square:?}");
            }
            for name in ["tagged.txt", "plain.txt"] {
                assert_eq!(parts_in(&window, name, "NameStain"), [], "{what}");
                assert_eq!(parts_in(&window, name, "LabelSquare"), [], "{what}");
            }
        }
    }
    // In the lines of the details the color ends 6px past the letters on both sides, whatever the column is.
    show_worn(&window, &models, &mut with, ViewMode::Details);
    let text = edges(&labelled(&window, "red.txt", AccessibleRole::Text).remove(0));
    let [stain] = parts_in(&window, "red.txt", "NameStain")[..] else {
        panic!("a color behind it");
    };
    assert!(same(stain.1, text.1 - 6.0), "{stain:?} {text:?}");
    assert!(
        stain.2 - stain.1 < 120.0,
        "as wide as its letters: {stain:?}"
    );
}

#[test]
fn a_selected_row_has_the_square_and_no_stain() {
    let window = window();
    let models = PaneModels::default();
    let files: [WornFile<'_>; 2] = [
        ("chosen.txt", Some(Label::Green), &[], true),
        ("other.txt", Some(Label::Green), &[], false),
    ];
    let mut state = wearing(&files);
    for mode in every_view() {
        show_worn(&window, &models, &mut state, mode);
        for (name, stains) in [("chosen.txt", 0), ("other.txt", 1)] {
            let count = |part: &str| parts_in(&window, name, part).len();
            assert_eq!(count("NameStain"), stains, "{name} in {mode:?}");
            assert_eq!(count("LabelSquare"), 1, "{name} in {mode:?}");
        }
    }
}

/// A theme with marks does not tell the labels by their colors: each square has its number, large enough to
/// read, and nothing lies behind the names.
#[test]
fn high_contrast_writes_the_number() {
    let window = window();
    let models = PaneModels::default();
    let names: Vec<String> = Label::ALL
        .map(|label| format!("{}.txt", label.key()))
        .into();
    let files: Vec<WornFile<'_>> = names
        .iter()
        .zip(Label::ALL)
        .map(|(name, label)| (name.as_str(), Some(label), &[][..], false))
        .collect();
    let mut state = wearing(&files);
    let squares = || -> Vec<ElementHandle> {
        ElementHandle::find_by_element_type_name(&window, "LabelSquare").collect()
    };
    let numbers = || {
        let inside = |square: &&ElementHandle| {
            let text = square.query_descendants().match_type_name("Text");
            let text = text.find_first();
            // It is as wide as what it reads: one that reads nothing has 3px, a digit 6 or more.
            text.is_some_and(|text| {
                let (number, square) = (edges(&text), edges(square));
                let wide = number.2 - number.1;
                wide >= 5.0 && number.1 >= square.1 && number.2 <= square.2
            })
        };
        squares().iter().filter(inside).count()
    };
    // The number that each square has.
    let rows = PaneModels::default().view(&state.panes()[0], true).rows;
    let mut given: Vec<i32> = rows.iter().map(|row| row.label).collect();
    given.sort_unstable();
    assert_eq!(given, [1, 2, 3, 4, 5, 6, 7]);
    for mode in every_view() {
        ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
        show_worn(&window, &models, &mut state, mode);
        assert_eq!(numbers(), 7, "{mode:?}");
        assert!(squares().iter().all(|square| square.size().width >= 14.0));
        let stains = ElementHandle::find_by_element_type_name(&window, "NameStain").count();
        assert_eq!(stains, 0, "{mode:?}");
        ui_bridge::show_theme(&window, &theme::Builtin::Dark.tokens());
        assert_eq!(numbers(), 0, "{mode:?}");
        assert_eq!(squares().len(), 7, "{mode:?}");
    }
}

/// Where a name and all its marks do not fit, its square stays longest: the word of its tag goes first, then
/// the others with it.
#[test]
fn a_narrow_name_keeps_the_square_and_drops_the_rest() {
    let window = window();
    let models = PaneModels::default();
    models.set_mark_split_names(true);
    let split = "\u{1112}\u{1161}\u{11ab} a long name of a file with a label.txt";
    let files: [WornFile<'_>; 1] = [(split, Some(Label::Red), &["여행"], false)];
    let mut state = wearing_in(&files, Some(Cloud::Local));
    window.set_checkbox_select(true);
    let mut shown = std::collections::BTreeSet::new();
    for width in (640..2400_u16).step_by(40) {
        window
            .window()
            .set_size(LogicalSize::new(f32::from(width), 500.0));
        show_worn(&window, &models, &mut state, ViewMode::Details);
        let text = edges(&labelled(&window, split, AccessibleRole::Text).remove(0));
        assert!(text.2 - text.1 >= 20.0, "a name of {text:?} at {width}");
        let count = |part: &str| parts_in(&window, split, part).len();
        let marks = parts_in(&window, split, "RowMarks");
        let icons = marks.iter().filter(|mark| mark.2 - mark.1 > 20.0).count();
        shown.insert((count("LabelSquare"), icons, count("RowTag")));
        for square in parts_in(&window, split, "LabelSquare") {
            assert!(square.1 >= text.2, "{square:?} on {text:?} at {width}");
        }
    }
    // From the narrowest to the widest.
    assert_eq!(
        shown.into_iter().collect::<Vec<_>>(),
        [(1, 0, 0), (1, 1, 0), (1, 1, 1)]
    );
    // An icon's name too, however small it is.
    for mode in every_view() {
        show_worn(&window, &models, &mut state, mode);
        assert_eq!(parts_in(&window, split, "LabelSquare").len(), 1, "{mode:?}");
    }
}

/// A screen reader hears the label and the tags of an item, which the small marks beside its name do not say;
/// with the column of the tags shown, the mark of them goes, and it hears them all the same.
#[test]
fn a_label_is_read_aloud() {
    let window = window();
    let models = PaneModels::default();
    let mut state = wearing(&[
        ("both.txt", Some(Label::Red), &["여행", "일"], false),
        ("tagged.txt", None, &["여행"], false),
        ("plain.txt", None, &[], false),
    ]);
    let says = |name: &str| {
        let row = labelled(&window, name, AccessibleRole::ListItem).remove(0);
        row.accessible_description().unwrap_or_default().to_string()
    };
    for mode in every_view() {
        show_worn(&window, &models, &mut state, mode);
        assert_eq!(says("both.txt"), "라벨 빨강, 태그 여행, 일", "{mode:?}");
        assert_eq!(says("tagged.txt"), "태그 여행", "{mode:?}");
        assert_eq!(says("plain.txt"), "", "{mode:?}");
    }
    show_worn(&window, &models, &mut state, ViewMode::Details);
    assert_eq!(parts_in(&window, "tagged.txt", "RowMarks").len(), 1);
    state.toggle_column(0, Column::Tags);
    show_worn(&window, &models, &mut state, ViewMode::Details);
    assert_eq!(parts_in(&window, "tagged.txt", "RowMarks"), []);
    assert_eq!(says("tagged.txt"), "태그 여행");
    assert_eq!(parts_in(&window, "both.txt", "LabelSquare").len(), 1);
}

/// Every theme, and one that the user made, gives the names as much color as they can be read on.
#[test]
fn the_window_has_as_much_color_behind_a_name_as_the_theme_takes() {
    let window = window();
    let shown = || window.global::<Theme<'_>>().get_stain();
    for builtin in theme::Builtin::ALL {
        let tokens = builtin.tokens();
        ui_bridge::show_theme(&window, &tokens);
        assert!(same(shown(), theme::stain_strength(&tokens)), "{builtin:?}");
    }
    // The colors that Rust reckons with are those that show, and the number in a square reads on each.
    for label in Label::ALL {
        let color = window
            .global::<Theme<'_>>()
            .invoke_label_color(i32::from(label.number()));
        let color = theme::Rgba::rgb(color.red(), color.green(), color.blue());
        assert_eq!(color, theme::label_color(label));
        let ink = window.global::<Theme<'_>>().get_on_label();
        let ink = theme::Rgba::rgb(ink.red(), ink.green(), ink.blue());
        assert!(theme::contrast(ink, color) >= 4.5, "{label:?}");
    }
    // Light gray letters on white: there is no room for a color, and nothing lies behind the names.
    let mut pale = theme::Builtin::Light.tokens();
    pale.color.text = theme::Rgba::rgb(0x77, 0x77, 0x77);
    ui_bridge::show_theme(&window, &pale);
    assert!(same(shown(), 0.0));
    let models = PaneModels::default();
    let mut state = wearing(&[("red.txt", Some(Label::Red), &[], false)]);
    show_worn(&window, &models, &mut state, ViewMode::Details);
    assert_eq!(parts_in(&window, "red.txt", "NameStain"), []);
    assert_eq!(parts_in(&window, "red.txt", "LabelSquare").len(), 1);
}

/// 태그 달기 as Rust shows it: two tags that all have, one that some have, and two to offer.
fn tags_view() -> TagsView {
    let chip = |text: &str, says: &str, spread| TagChipView {
        text: text.into(),
        says: says.into(),
        spread,
    };
    TagsView {
        serial: 1,
        items: "항목 3개".into(),
        chips: ModelRc::new(slint::VecModel::from(vec![
            chip("여행", "태그 여행", 0),
            chip("바다", "태그 바다", 0),
            chip("일", "태그 일, 일부 항목에만 있음", 1),
        ])),
        text: SharedString::new(),
        takes: 0,
        offers: ModelRc::new(slint::VecModel::from(vec!["산".into(), "집".into()])),
        at: -1,
        problem: SharedString::new(),
    }
}

/// A window that shows `view` in 태그 달기 and notes each of its calls.
fn tags_window(view: TagsView) -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tags_edited(move |text| record.note(format!("edited {text}")));
    let record = calls.clone();
    window.on_tags_act(move |what, index| record.note(format!("{what:?} {index}")));
    let record = calls.clone();
    window.on_tags_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        true
    });
    window.set_tags_view(view);
    window.set_dialog(DialogKind::Tags);
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// Enter that ends a syllable which an input method composes gives no tag: the field has it then, and the
/// next Enter gives the tag (META-02).
#[test]
fn the_tag_dialog_takes_hangul() {
    let (window, calls) = tags_window(tags_view());
    let field = || labelled(&window, "태그", AccessibleRole::TextInput).remove(0);
    let confirm = || {
        labelled(&window, "확인", AccessibleRole::Button)
            .pop()
            .expect("the button")
    };
    // The keys are in the field as it opens.
    compose(&window, "행");
    slint::platform::update_timers_and_animations();
    assert_eq!(confirm().accessible_enabled(), Some(false));
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::DownArrow);
    press(&window, Key::Backspace);
    confirm().invoke_accessible_default_action();
    assert_eq!(calls.take(), [""; 0], "none of them while it is composed");
    commit_composition(&window, "행");
    slint::platform::update_timers_and_animations();
    assert_eq!(confirm().accessible_enabled(), Some(true));
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["edited 행", "Add 0"]);
    assert_eq!(field().accessible_value().as_deref(), Some("행"));
    // Esc closes, composed or not: the letters are of no use then.
    compose(&window, "ㄱ");
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// The field asks for what its keys mean, and takes what Rust makes of it, while the keys stay in it.
#[test]
fn the_tag_dialog_s_field_offers_gives_and_takes_back() {
    let (window, calls) = tags_window(tags_view());
    let field = || labelled(&window, "태그", AccessibleRole::TextInput).remove(0);
    press(&window, Key::DownArrow);
    press(&window, Key::UpArrow);
    press(&window, Key::Backspace);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["Down 0", "Up 0", "Back 0", "Add 0"]);
    for key in ["a", "b"] {
        chord(&window, &[key]);
    }
    // Backspace is the field's own while something is in it.
    press(&window, Key::Backspace);
    assert_eq!(calls.take(), ["edited a", "edited ab", "edited a"]);
    // Rust gave it: another number, and the field is empty; the next letter goes into it.
    window.set_tags_view(TagsView {
        takes: 1,
        ..tags_view()
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some(""));
    chord(&window, &["c"]);
    assert_eq!(calls.take(), ["edited c"]);
    // What changes without that number leaves what is typed.
    window.set_tags_view(TagsView {
        takes: 1,
        at: 1,
        ..tags_view()
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(field().accessible_value().as_deref(), Some("c"));
    let offers = || labelled(&window, "집", AccessibleRole::ListItem).remove(0);
    assert_eq!(offers().accessible_item_selected(), Some(true));
    // A click on one of them gives it, and the keys are in the field again.
    offers().mock_single_click(slint::platform::PointerEventButton::Left);
    chord(&window, &["d"]);
    assert_eq!(calls.take(), ["Offer 1", "edited cd"]);
    // Why what is typed is no tag shows, and is no reason to close.
    window.set_tags_view(TagsView {
        takes: 1,
        problem: "태그는 50자까지 쓸 수 있습니다".into(),
        ..tags_view()
    });
    let problem = labelled(
        &window,
        "태그는 50자까지 쓸 수 있습니다",
        AccessibleRole::Text,
    );
    assert_eq!(problem.len(), 1);
}

#[test]
fn the_tag_dialog_s_stops_take_the_keys_in_turn() {
    let (window, calls) = tags_window(tags_view());
    // Shift+Tab from the field: the chips, where the arrows go along them and Space and Enter press one.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::RightArrow);
    press(&window, Key::RightArrow);
    press(&window, Key::RightArrow);
    press(&window, Key::Return);
    press(&window, Key::LeftArrow);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["Toggle 0", "Toggle 2", "Toggle 1"]);
    // Again: the button, then 취소.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["accepted", "cancelled"]);
    // Tab the other way round, and back into the field.
    press(&window, Key::Tab);
    press(&window, Key::Return);
    press(&window, Key::Tab);
    press(&window, Key::Tab);
    chord(&window, &["x"]);
    assert_eq!(calls.take(), ["accepted", "edited x"]);
    // Each chip says what it is, and a click presses it.
    let chip = labelled(
        &window,
        "태그 일, 일부 항목에만 있음",
        AccessibleRole::Button,
    );
    assert_eq!(chip.len(), 1);
    chip[0].mock_single_click(slint::platform::PointerEventButton::Left);
    assert_eq!(calls.take(), ["Toggle 2"]);
    // The last chip goes: the keys on it go to the field, not into the dark.
    press_shifted(&window, Key::Tab);
    window.set_tags_view(TagsView {
        chips: ModelRc::default(),
        ..tags_view()
    });
    slint::platform::update_timers_and_animations();
    chord(&window, &["y"]);
    assert_eq!(calls.take(), ["edited xy"]);
    // Without a chip Shift+Tab passes them over.
    press_shifted(&window, Key::Tab);
    press(&window, Key::Space);
    assert_eq!(calls.take(), ["accepted"]);
}

/// 라벨 이름 바꾸기 as Rust shows it, where red has a name.
fn label_names_view() -> LabelNamesView {
    let colors = ["빨강", "주황", "노랑", "초록", "파랑", "보라", "회색"];
    let model = |texts: Vec<SharedString>| ModelRc::new(slint::VecModel::from(texts));
    LabelNamesView {
        serial: 1,
        colors: model(colors.map(SharedString::from).into()),
        says: model(
            colors
                .map(|color| format!("{color} 라벨의 이름").into())
                .into(),
        ),
        texts: model(
            colors
                .map(|color| if color == "빨강" { "중요" } else { "" }.into())
                .into(),
        ),
        wrong: ModelRc::new(slint::VecModel::from(vec![false; 7])),
        problem: SharedString::new(),
    }
}

/// The names of the labels are seven fields, one after another, each with its color's name while it is empty;
/// Enter in one is the button, and ends a composed letter alone (META-01).
#[test]
fn the_names_of_the_labels_are_seven_fields() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_label_name_edited(move |label, text| record.note(format!("{label} {text}")));
    let record = calls.clone();
    window.on_label_names_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_label_names_view(label_names_view());
    window.set_dialog(DialogKind::LabelNames);
    slint::platform::update_timers_and_animations();
    let field = |color: &str| {
        let label = format!("{color} 라벨의 이름");
        labelled(&window, &label, AccessibleRole::TextInput).remove(0)
    };
    let confirm = || {
        labelled(&window, "확인", AccessibleRole::Button)
            .pop()
            .expect("the button")
    };
    assert_eq!(field("빨강").accessible_value().as_deref(), Some("중요"));
    assert_eq!(field("회색").accessible_value().as_deref(), Some(""));
    let squares = ElementHandle::find_by_element_type_name(&window, "LabelSquare").count();
    assert_eq!(squares, 7);
    // The keys start in the first, whose name they replace.
    chord(&window, &["a"]);
    press(&window, Key::Tab);
    chord(&window, &["b"]);
    for _ in 0..5 {
        press(&window, Key::Tab);
    }
    chord(&window, &["c"]);
    assert_eq!(calls.take(), ["0 a", "1 b", "6 c"]);
    compose(&window, "ㄱ");
    slint::platform::update_timers_and_animations();
    assert_eq!(confirm().accessible_enabled(), Some(false));
    press(&window, Key::Return);
    press(&window, Key::Tab);
    assert_eq!(calls.take(), [""; 0]);
    commit_composition(&window, "가");
    slint::platform::update_timers_and_animations();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["6 c가", "accepted"]);
    // 취소, the button, and the first field again, all of it chosen.
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    press(&window, Key::Space);
    press(&window, Key::Tab);
    chord(&window, &["d"]);
    assert_eq!(calls.take(), ["cancelled", "accepted", "0 d"]);
    // A name that is too long says so and holds the button; what is typed stays, and so do the keys.
    let mut wrong = vec![false; 7];
    wrong[0] = true;
    let why = "라벨의 이름은 30자까지 쓸 수 있습니다";
    window.set_label_names_view(LabelNamesView {
        wrong: ModelRc::new(slint::VecModel::from(wrong)),
        problem: why.into(),
        ..label_names_view()
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(labelled(&window, why, AccessibleRole::Text).len(), 1);
    assert_eq!(confirm().accessible_enabled(), Some(false));
    press(&window, Key::Return);
    chord(&window, &["e"]);
    assert_eq!(calls.take(), ["0 de"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// The two windows about labels and tags lie whole in the smallest window at the largest look, in both
/// languages, with chips as long as they get and a reason that shows; a change of language while one is open
/// changes its words and leaves what was typed.
#[test]
fn the_windows_of_labels_and_tags_fit_the_smallest_window() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    show_look(&window, 2, 130);
    let long = "가나다라마바사아자차카타파하".repeat(3);
    let chips: Vec<TagChipView> = (0..12)
        .map(|number| TagChipView {
            text: format!("{long}{number}").into(),
            says: format!("{number}").into(),
            spread: number % 3,
        })
        .collect();
    window.set_tags_view(TagsView {
        items: long.clone().into(),
        chips: ModelRc::new(slint::VecModel::from(chips)),
        offers: ModelRc::new(slint::VecModel::from(vec![long.clone().into(); 5])),
        problem: long.clone().into(),
        ..tags_view()
    });
    window.set_label_names_view(LabelNamesView {
        problem: long.into(),
        ..label_names_view()
    });
    let lies_within = |inner: &ElementHandle, outer: (f32, f32, f32, f32), what: &str| {
        let inner = edges(inner);
        assert!(
            inner.0 >= outer.0 && inner.1 >= outer.1 && inner.2 <= outer.2 && inner.3 <= outer.3,
            "{what}: {inner:?} in {outer:?}"
        );
    };
    for (kind, title, first) in [
        (DialogKind::Tags, "tags-window", "tags-field"),
        (DialogKind::LabelNames, "label-names-window", ""),
    ] {
        window.set_dialog(kind);
        slint::platform::update_timers_and_animations();
        chord(&window, &["x"]);
        for lang in [Lang::Ko, Lang::En] {
            let words = Localizer::new(lang);
            ui_bridge::speak_in(&window, &words);
            slint::platform::update_timers_and_animations();
            let what = format!("{title} in {lang:?}");
            let one = |label: &str, role| {
                labelled(&window, label, role)
                    .pop()
                    .unwrap_or_else(|| panic!("{what}: no {label:?}"))
            };
            let frame = one(&words.text(title, &[]), AccessibleRole::Groupbox);
            lies_within(&frame, (0.0, 0.0, 900.0, 560.0), &what);
            for button in ["common-cancel", "common-ok"] {
                let button = one(&words.text(button, &[]), AccessibleRole::Button);
                lies_within(&button, edges(&frame), &what);
            }
            if !first.is_empty() {
                let field = one(&words.text(first, &[]), AccessibleRole::TextInput);
                assert_eq!(field.accessible_value().as_deref(), Some("x"), "{what}");
            }
        }
        window.set_dialog(DialogKind::None);
    }
}

#[test]
fn the_text_fields_keep_their_own_clipboard_keys() {
    let window = window();
    let keys = Calls::default();
    let record = keys.clone();
    let control = special(Key::Control);
    let shift = special(Key::Shift);
    let modifier = [control.clone(), shift.clone()];
    window.on_key(move |text, ctrl, shift, _, _, _| {
        if !modifier.contains(&text.to_string()) {
            record.note(format!("{text} {ctrl} {shift}"));
        }
        true
    });
    let clipboard_keys = |window: &MainWindow| {
        for key in ["c", "x", "v"] {
            chord(window, &[&control, key]);
        }
        chord(window, &[&control, &shift, "C"]);
    };
    // The panes take them as shortcuts.
    clipboard_keys(&window);
    assert_eq!(
        keys.take(),
        [
            "c true false",
            "x true false",
            "v true false",
            "C true true"
        ]
    );
    // The filter box copies, cuts and pastes its text itself.
    let field = labelled(&window, "이 폴더에서 거르기", AccessibleRole::TextInput).remove(0);
    field.mock_single_click(slint::platform::PointerEventButton::Left);
    clipboard_keys(&window);
    assert_eq!(keys.take(), Vec::<String>::new());
    press(&window, Key::Escape);
    // So does the path field, while a syllable is composed too.
    let mut view = window.get_left_pane();
    view.path_text = "/start".into();
    window.set_left_pane(view);
    window.invoke_edit_path(0);
    clipboard_keys(&window);
    compose(&window, "ㄱ");
    clipboard_keys(&window);
    assert_eq!(keys.take(), Vec::<String>::new());
}

/// The place that a drag of rows names at `to`, after a press at `from` and a drag past the
/// threshold, as the window's own drop areas name it (`drop-check`); `None` where no place
/// takes drops. The drag is let go there.
fn named_by_a_drag(
    window: &MainWindow,
    calls: &DragCalls,
    from: LogicalPosition,
    to: LogicalPosition,
) -> Option<DropSpot> {
    pointer(window, "press", from);
    for step in [10.0, 20.0, 30.0] {
        pointer(window, "move", LogicalPosition::new(from.x + step, from.y));
    }
    let before = calls.checks.borrow().len();
    pointer(window, "move", to);
    let named = calls.checks.borrow()[before..].last().copied();
    pointer(window, "release", to);
    calls.drops.borrow_mut().clear();
    named.and_then(|(_, place, side, index)| ui_bridge::spot_of(place, side, index))
}

/// What the window finds at `at` for a drag of another app (`spot-at`, through the bridge).
fn found_at(window: &MainWindow, at: LogicalPosition) -> Option<DropSpot> {
    ui_bridge::drop_spot(window, WindowPoint { x: at.x, y: at.y })
}

/// The window of [`drag_window`], whose tree has two favorites and two drives: rows of three
/// heights (a head over the first of each, a drive's space bar).
fn drop_window() -> (MainWindow, Rc<DragCalls>, Rc<TreeRows>) {
    let (window, calls, _models, tree_rows) = drag_window();
    let base = std::env::temp_dir();
    let place = |label: &str, kind: PlaceKind| Place {
        label: label.to_owned(),
        path: VPath::local(base.join(label)).expect("a local path"),
        kind,
        space: None,
        ejects: None,
    };
    let places = [
        place("홈", PlaceKind::Favorite(KnownFolder::Home)),
        place("문서", PlaceKind::Favorite(KnownFolder::Documents)),
        place("디스크", PlaceKind::Drive),
        place("USB", PlaceKind::Drive),
    ];
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots(
        places
            .iter()
            .map(|place| (place.label.clone(), place.path.clone())),
    );
    tree_rows.sync(&tree, &places);
    (window, calls, tree_rows)
}

#[test]
fn spot_at_finds_where_a_drag_of_rows_would_drop() {
    let (window, calls, _tree) = drop_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let docs = centre_of(&window, "docs", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let y_txt = centre_of(&window, "y.txt", AccessibleRole::ListItem);
    let tabs: Vec<LogicalPosition> = labelled(&window, "listed", AccessibleRole::Tab)
        .iter()
        .map(centre)
        .collect();
    assert_eq!(tabs.len(), 2, "a tab in each pane");
    let tree: Vec<LogicalPosition> = ["홈", "문서", "디스크", "USB"]
        .into_iter()
        .map(|label| centre_of(&window, label, AccessibleRole::ListItem))
        .collect();
    let toolbar = centre_of(&window, "새 폴더", AccessibleRole::Button);
    let convert = centre_of(&window, "파일 바꾸기", AccessibleRole::Button);
    let below = |at: LogicalPosition| LogicalPosition::new(at.x, at.y + 200.0);
    let head = |at: LogicalPosition| LogicalPosition::new(at.x, at.y - 40.0);
    let points = [
        docs,
        x_txt,
        below(x_txt),
        head(docs),
        backup,
        y_txt,
        below(y_txt),
        // The right edge of the second row, and the top of the first.
        LogicalPosition::new(y_txt.x + 150.0, y_txt.y + 15.0),
        LogicalPosition::new(backup.x, backup.y - 15.0),
        tabs[0],
        tabs[1],
        tree[0],
        tree[1],
        tree[2],
        tree[3],
        // A drive's head, which is the empty part of the list of favorites, and the top and
        // bottom edges of the favorites, which are the gaps between them.
        LogicalPosition::new(tree[2].x, tree[2].y - 40.0),
        LogicalPosition::new(tree[1].x, tree[1].y - 14.0),
        LogicalPosition::new(tree[1].x, tree[1].y + 14.0),
        LogicalPosition::new(tree[0].x, tree[0].y - 14.0),
        // The margin of the tree, which takes nothing.
        LogicalPosition::new(tree[0].x - 100.0, tree[0].y),
        toolbar,
        convert,
    ];
    let compare = |what: &str| {
        for at in points {
            let named = named_by_a_drag(&window, &calls, x_txt, at);
            assert_eq!(found_at(&window, at), named, "{what}: {at:?}");
        }
    };
    compare("two panes and the tree");
    // It names what a drag names, which is not nothing everywhere.
    let spot = |at| found_at(&window, at);
    assert_eq!(
        spot(backup),
        Some(DropSpot::Pane {
            side: 1,
            row: Some(0)
        })
    );
    assert_eq!(
        spot(below(y_txt)),
        Some(DropSpot::Pane { side: 1, row: None })
    );
    assert_eq!(spot(tabs[1]), Some(DropSpot::Tab { side: 1, index: 0 }));
    assert_eq!(spot(tree[0]), Some(DropSpot::Tree { tree: 0, row: 0 }));
    assert_eq!(spot(tree[3]), Some(DropSpot::Tree { tree: 0, row: 3 }));
    assert_eq!(spot(toolbar), None);
    assert_eq!(spot(convert), Some(DropSpot::Convert));
    // One pane: the hidden one takes nothing, the one that shows takes its whole room. The tree
    // put away: its room is the panes'.
    window.set_dual_pane(false);
    compare("one pane");
    window.set_show_tree(false);
    compare("one pane, no tree");
    assert_ne!(spot(tree[0]), Some(DropSpot::Tree { tree: 0, row: 0 }));
    window.set_dual_pane(true);
    window.set_show_tree(true);
    assert_eq!(spot(tree[1]), Some(DropSpot::Tree { tree: 0, row: 1 }));

    // Nothing takes a drop while a dialog, quick look or a menu of the window shows over it.
    window.set_dialog(DialogKind::Confirm);
    for at in points {
        assert_eq!(spot(at), None, "{at:?}");
    }
    window.set_dialog(DialogKind::None);
    window.set_quick_look(true);
    assert_eq!(spot(backup), None);
    window.set_quick_look(false);
    window.invoke_show_drop_menu(true, true, true, true);
    assert_eq!(spot(backup), None);
    press(&window, Key::Escape);
    assert_eq!(
        spot(backup),
        Some(DropSpot::Pane {
            side: 1,
            row: Some(0)
        })
    );
}

/// A state whose left pane lists the folder `docs` and the file `x.txt`, and whose sidebar lists
/// the known folders `홈` and `문서` and the drives `디스크` and `USB`: the places of
/// [`drop_window`], with an app state behind them.
fn favorites_state() -> (AppState, Vec<Place>) {
    let base = std::env::temp_dir();
    let place = |label: &str, kind: PlaceKind| Place {
        label: label.to_owned(),
        path: VPath::local(base.join(label)).expect("a local path"),
        kind,
        space: None,
        ejects: None,
    };
    let places = vec![
        place("홈", PlaceKind::Favorite(KnownFolder::Home)),
        place("문서", PlaceKind::Favorite(KnownFolder::Documents)),
        place("디스크", PlaceKind::Drive),
        place("USB", PlaceKind::Drive),
    ];
    let left = VPath::local(base.join("listed")).expect("a local path");
    let right = VPath::local(base.join("listed-right")).expect("a local path");
    let (mut state, effects) = AppState::new(left, right, None);
    let listings = [
        vec![
            entry("docs", EntryKind::Dir, 0),
            entry("x.txt", EntryKind::File, 10),
        ],
        vec![
            entry("백업", EntryKind::Dir, 0),
            entry("y.txt", EntryKind::File, 10),
        ],
    ];
    for (effect, entries) in effects.iter().zip(listings) {
        let Effect::Load(request) = effect else {
            panic!("a listing: {effect:?}");
        };
        state.loaded(LoadEvent::Listed {
            generation: request.generation,
            entries,
        });
    }
    state.set_places(&places);
    (state, places)
}

#[test]
fn a_folder_dropped_between_favorites_shows_the_line_and_is_added() {
    let (window, _calls, tree_rows) = drop_window();
    let (state, _places) = favorites_state();
    let state = Rc::new(RefCell::new(state));
    // The window's drag callbacks answer from the app state, as the controller does.
    let weak = window.as_weak();
    let shared = Rc::clone(&state);
    window.on_row_clicked(move |side, i, ctrl, shift, _| {
        let mut state = shared.borrow_mut();
        state.press_row(
            usize::from(side == 1),
            usize::try_from(i).unwrap_or(0),
            ctrl,
            shift,
        );
        if let Some(window) = weak.upgrade() {
            window.set_drag_data(ui_bridge::drag_payload(state.drag_id()));
        }
    });
    let shared = Rc::clone(&state);
    window.on_drop_check(move |data, place, side, i| {
        let Some(spot) = ui_bridge::spot_of(place, side, i) else {
            return DragAction::None;
        };
        let hover = shared
            .borrow_mut()
            .drop_hover(ui_bridge::drag_id(&data), spot);
        match hover {
            Hover::Keeps { .. } => DragAction::Copy,
            Hover::Takes(_) => DragAction::Move,
            _ => DragAction::None,
        }
    });
    let shared = Rc::clone(&state);
    let rows = Rc::clone(&tree_rows);
    window.on_drop_items(move |data, place, side, i| {
        let Some(spot) = ui_bridge::spot_of(place, side, i) else {
            return DragAction::None;
        };
        let mut state = shared.borrow_mut();
        state.drop_items(ui_bridge::drag_id(&data), spot);
        rows.sync(state.tree(), state.places());
        DragAction::None
    });

    let docs = centre_of(&window, "docs", AccessibleRole::ListItem);
    let home = labelled(&window, "홈", AccessibleRole::ListItem);
    let documents = labelled(&window, "문서", AccessibleRole::ListItem);
    assert_eq!((home.len(), documents.len()), (1, 1));
    let top = documents[0].absolute_position();
    let size = documents[0].size();
    // The top edge of 문서 is the gap between 홈 and 문서; the middle of the row is the row.
    let gap = LogicalPosition::new(top.x + size.width / 2.0, top.y + 2.0);
    let middle = centre(&documents[0]);
    let line = || labelled(&window, "끼워 넣을 자리", AccessibleRole::Image);

    // Over the middle of a favorite there is no line: the row's own frame shows.
    drag_to(&window, docs, middle);
    assert_eq!(line().len(), 0);
    // Over the gap between two favorites a line shows, between them.
    pointer(&window, "move", gap);
    let shown = line();
    assert_eq!(shown.len(), 1, "one line between the favorites");
    let at = shown[0].absolute_position();
    assert!(
        (at.y - (top.y - 1.0)).abs() < 1.5,
        "{at:?} at the edge of {top:?}"
    );
    // Let go there: the folder is a favorite now, between the two, and nothing was moved.
    pointer(&window, "release", gap);
    assert_eq!(line().len(), 0, "the line goes with the drag");
    let state = state.borrow();
    let names: Vec<&str> = state.favorites().iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["홈", "docs", "문서"]);
    assert_eq!(
        state
            .places()
            .iter()
            .map(|p| p.label.as_str())
            .collect::<Vec<_>>(),
        ["홈", "docs", "문서", "디스크", "USB"]
    );
    // The window lists them.
    assert_eq!(
        labelled(&window, "docs", AccessibleRole::ListItem).len(),
        2,
        "the pane's row and the new favorite"
    );
    // The pane still lists its rows.
    assert_eq!(state.panes()[0].active_tab().visible().len(), 2);
}

#[test]
fn a_favorite_dragged_by_its_row_names_the_gap_it_is_over() {
    let (window, _calls, _tree) = drop_window();
    // Rust readies what the drag of a favorite carries as the press on its row shows it.
    // (A drag starts only with a payload to carry: this one is no favorite's.)
    window.set_favorite_drag_data(ui_bridge::favorite_payload(usize::MAX, ""));
    let weak = window.as_weak();
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&pressed);
    window.on_favorite_pressed(move |i| {
        record.borrow_mut().push(i);
        if let Some(window) = weak.upgrade() {
            window.set_favorite_drag_data(ui_bridge::favorite_payload(
                usize::try_from(i).unwrap_or(0),
                "folder",
            ));
        }
    });
    let checks = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&checks);
    window.on_drop_check(move |data, place, side, i| {
        record
            .borrow_mut()
            .push((ui_bridge::favorite_dragged(&data), place, side, i));
        DragAction::Move
    });
    let documents = labelled(&window, "문서", AccessibleRole::ListItem);
    let home = centre_of(&window, "홈", AccessibleRole::ListItem);
    let top = documents[0].absolute_position();
    let size = documents[0].size();
    let lower_half = LogicalPosition::new(top.x + size.width / 2.0, top.y + size.height * 0.7);
    // Dragging a favorite takes the rows by halves: the lower half of 문서 is the gap after it.
    drag_to(&window, home, lower_half);
    assert_eq!(pressed.borrow().as_slice(), [0]);
    let last = checks.borrow().last().cloned().expect("a hover");
    assert_eq!(
        last,
        (Some((0, "folder".to_owned())), DropPlace::Favorites, 0, 2)
    );
    // The line shows after 문서, at the bottom of its row.
    let line = labelled(&window, "끼워 넣을 자리", AccessibleRole::Image);
    assert_eq!(line.len(), 1);
    let at = line[0].absolute_position();
    assert!((at.y - (top.y + size.height - 1.0)).abs() < 1.5, "{at:?}");
    pointer(&window, "release", lower_half);
    assert_eq!(
        labelled(&window, "끼워 넣을 자리", AccessibleRole::Image).len(),
        0
    );
}

#[test]
fn the_group_of_recent_folders_lies_between_the_favorites_and_the_drives() {
    let (window, _calls, tree_rows) = drop_window();
    let (state, _places) = favorites_state();
    let block = |folded: bool| RecentBlock {
        folded,
        folders: ["r1", "r2"]
            .into_iter()
            .map(|label| RecentFolder {
                label: label.to_owned(),
                place: "/tmp".to_owned(),
                missing: label == "r2",
                selected: false,
            })
            .collect(),
        missing_favorites: std::collections::HashSet::new(),
    };
    tree_rows.set_recent(block(false));
    tree_rows.sync(state.tree(), state.places());
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&clicked);
    window.on_tree_clicked(move |_, index| record.borrow_mut().push(index));

    let y = |label: &str| centre_of(&window, label, AccessibleRole::ListItem).y;
    let order = ["홈", "문서", "최근 폴더", "r1", "r2", "디스크", "USB"];
    for pair in order.windows(2) {
        assert!(y(pair[0]) < y(pair[1]), "{pair:?}");
    }
    // The rows of the list count the group's rows; the tree keeps its own numbers.
    assert_eq!(tree_rows.slot_at(1), RowSlot::Tree(1));
    assert_eq!(tree_rows.slot_at(2), RowSlot::RecentHead);
    assert_eq!(tree_rows.slot_at(3), RowSlot::Recent(0));
    assert_eq!(tree_rows.slot_at(4), RowSlot::Recent(1));
    assert_eq!(tree_rows.slot_at(5), RowSlot::Tree(2));
    assert_eq!(tree_rows.display_of(1), 1);
    assert_eq!(tree_rows.display_of(2), 5);
    // A click on the head, on a folder and on a folder that is gone (dim) all reach Rust, with
    // the row's place in the list.
    for label in ["최근 폴더", "r1", "r2", "디스크"] {
        let at = centre_of(&window, label, AccessibleRole::ListItem);
        pointer(&window, "move", at);
        pointer(&window, "press", at);
        pointer(&window, "release", at);
    }
    assert_eq!(clicked.borrow().as_slice(), [2, 3, 4, 5]);
    // Folded, only the head is left.
    tree_rows.set_recent(block(true));
    tree_rows.sync(state.tree(), state.places());
    assert_eq!(labelled(&window, "r1", AccessibleRole::ListItem).len(), 0);
    assert_eq!(
        labelled(&window, "최근 폴더", AccessibleRole::ListItem).len(),
        1
    );
    assert_eq!(tree_rows.slot_at(3), RowSlot::Tree(2));
    // No recent folder, no group.
    tree_rows.set_recent(RecentBlock::default());
    tree_rows.sync(state.tree(), state.places());
    assert_eq!(
        labelled(&window, "최근 폴더", AccessibleRole::ListItem).len(),
        0
    );
    assert_eq!(tree_rows.slot_at(2), RowSlot::Tree(2));
}

#[test]
fn spot_at_finds_the_gaps_between_the_favorites_and_the_empty_part_of_their_list() {
    let (window, calls, _tree) = drop_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let tree: Vec<LogicalPosition> = ["홈", "문서", "디스크", "USB"]
        .into_iter()
        .map(|label| centre_of(&window, label, AccessibleRole::ListItem))
        .collect();
    let spot = |at| found_at(&window, at);
    // The edges of the favorites are the gaps between them, the heads and the margins of the
    // list its empty part: a folder dropped there is kept as a favorite. A drag of rows names
    // the same.
    let cases = [
        (
            LogicalPosition::new(tree[1].x, tree[1].y - 14.0),
            DropSpot::Favorites { index: Some(1) },
        ),
        (
            LogicalPosition::new(tree[1].x, tree[1].y + 14.0),
            DropSpot::Favorites { index: Some(2) },
        ),
        (
            LogicalPosition::new(tree[0].x, tree[0].y - 14.0),
            DropSpot::Favorites { index: Some(0) },
        ),
        (
            LogicalPosition::new(tree[2].x, tree[2].y - 40.0),
            DropSpot::Favorites { index: None },
        ),
        (tree[1], DropSpot::Tree { tree: 0, row: 1 }),
    ];
    for (at, wanted) in cases {
        assert_eq!(spot(at), Some(wanted), "{at:?}");
        assert_eq!(
            named_by_a_drag(&window, &calls, x_txt, at),
            Some(wanted),
            "{at:?}"
        );
    }
}

#[test]
fn spot_at_finds_the_items_of_the_icon_views_as_their_drag_does() {
    let (window, calls, _tree) = drop_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    for mode in [ViewMode::List, ViewMode::LargeIcons] {
        // The right pane in the mode, its two items where its view puts them.
        let mut view = window.get_right_pane();
        view.mode = mode.number();
        window.set_right_pane(view);
        let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
        let y_txt = centre_of(&window, "y.txt", AccessibleRole::ListItem);
        for at in [
            backup,
            y_txt,
            LogicalPosition::new(y_txt.x + 400.0, y_txt.y + 300.0),
        ] {
            let named = named_by_a_drag(&window, &calls, x_txt, at);
            assert_eq!(found_at(&window, at), named, "{mode:?}: {at:?}");
        }
        assert_eq!(
            found_at(&window, backup),
            Some(DropSpot::Pane {
                side: 1,
                row: Some(0)
            })
        );
    }
}

#[test]
fn the_place_a_drag_of_another_app_takes_is_kept_until_the_drag_is_gone() {
    let (window, _calls, _tree) = drop_window();
    // Rust names the place, or none; the window keeps it until the drag is gone.
    let spot = DropSpot::Pane {
        side: 1,
        row: Some(0),
    };
    window.set_outside_drop(ui_bridge::drop_at(Some(spot)));
    let shown = window.get_outside_drop();
    assert_eq!(
        (shown.found, shown.place, shown.side, shown.index),
        (true, DropPlace::List, 1, 0)
    );
    assert_eq!(
        ui_bridge::spot_of(shown.place, shown.side, shown.index),
        Some(spot)
    );
    window.invoke_drag_gone();
    assert!(!window.get_outside_drop().found);
    assert!(!ui_bridge::drop_at(None).found);
}

#[test]
fn a_list_frames_the_place_a_drag_of_another_app_takes_as_a_drag_of_rows_does() {
    let (window, _calls, _tree) = drop_window();
    // What the list of the place frames (`outside-target`): a folder row, the list itself (for a
    // file row and below the rows: the pane's folder), or nothing.
    let target = |spot: Option<DropSpot>| {
        window.set_outside_drop(ui_bridge::drop_at(spot));
        window.get_outside_target()
    };
    let pane = |side: usize, row: Option<usize>| Some(DropSpot::Pane { side, row });
    for mode in [ViewMode::Details, ViewMode::List, ViewMode::LargeIcons] {
        let mut view = window.get_right_pane();
        view.mode = mode.number();
        window.set_right_pane(view);
        // The right pane: the folder `백업`, then `y.txt`.
        assert_eq!(target(pane(1, Some(0))), 0, "{mode:?}");
        assert_eq!(target(pane(1, Some(1))), -1, "{mode:?}");
        assert_eq!(target(pane(1, None)), -1, "{mode:?}");
        // A row it does not have counts as the list.
        assert_eq!(target(pane(1, Some(7))), -1, "{mode:?}");
        // The left pane: the folder `docs`, then `x.txt`.
        assert_eq!(target(pane(0, Some(0))), 0, "{mode:?}");
        assert_eq!(target(pane(0, Some(1))), -1, "{mode:?}");
        // A tab, a row of the tree, or no place: no list frames anything.
        assert_eq!(
            target(Some(DropSpot::Tab { side: 1, index: 0 })),
            -2,
            "{mode:?}"
        );
        assert_eq!(
            target(Some(DropSpot::Tree { tree: 0, row: 0 })),
            -2,
            "{mode:?}"
        );
        assert_eq!(target(None), -2, "{mode:?}");
        target(pane(1, Some(0)));
        window.invoke_drag_gone();
        assert_eq!(window.get_outside_target(), -2, "{mode:?}");
    }
}

#[test]
fn drops_are_refused_while_a_window_or_a_list_shows_over_the_panes() {
    let (window, _calls, _tree) = drop_window();
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let taken = Some(DropSpot::Pane {
        side: 1,
        row: Some(0),
    });
    let refused = |window: &MainWindow| (window.invoke_drops_blocked(), found_at(window, backup));
    assert_eq!(refused(&window), (false, taken));
    // `drops-blocked` is what `spot-at` refuses by, and what the drop of winit's files (Linux)
    // asks.
    window.set_dialog(DialogKind::Confirm);
    assert_eq!(refused(&window), (true, None));
    window.set_dialog(DialogKind::None);
    window.set_quick_look(true);
    assert_eq!(refused(&window), (true, None));
    window.set_quick_look(false);
    window.set_subfolders(folder_menu(&["docs", "src"], -1, ""));
    assert_eq!(refused(&window), (true, None));
    window.set_subfolders(FolderMenuView::default());
    window.invoke_show_drop_menu(true, true, true, true);
    assert_eq!(refused(&window), (true, None));
    press(&window, Key::Escape);
    assert_eq!(refused(&window), (false, taken));
}

/// A step of a drag of another app over `at`, as the controller shows it
/// (`Controller::outside_over`): the pointer is there, and the place under it, whether it takes
/// the drag or not, scrolls when the drag is held near its ends.
fn outside_step(window: &MainWindow, at: LogicalPosition) {
    let pointer = window.global::<DragPointer<'_>>();
    pointer.set_x(at.x);
    pointer.set_y(at.y);
    window.set_outside_over(ui_bridge::drop_place(
        window,
        WindowPoint { x: at.x, y: at.y },
    ));
}

#[test]
fn a_drag_of_another_app_held_at_the_ends_of_a_list_or_the_tree_scrolls_them() {
    let (window, _calls, models, tree_rows) = drag_window();
    let asked = count_moved_under(&window);
    window.set_right_pane(models[1].view(&long_pane(60), false));
    let (top, bottom) = top_and_bottom(&element_of(&window, "FileList::list", true));
    assert!(shows(&window, "f000"));
    assert!(!shows(&window, "f059"));

    // DND-08: held within 24px of the bottom, the list scrolls a step at a time to its last
    // row, as under a drag of rows; no drag of Slint's is under way.
    outside_step(&window, bottom);
    assert!(!window.global::<DragPointer<'_>>().get_over());
    assert!(scroll_cue_shows(&window));
    run_for(6000);
    assert!(shows(&window, "f059"));
    assert!(!shows(&window, "f000"));
    assert!(asked.get() > 10, "{}", asked.get());
    // At the end it stops; held at the top, it goes back to the first row.
    assert!(!scroll_cue_shows(&window));
    outside_step(&window, top);
    run_for(6000);
    assert!(shows(&window, "f000"));
    assert!(!shows(&window, "f059"));
    // Away from the ends it stays.
    outside_step(
        &window,
        LogicalPosition::new(top.x, f32::midpoint(top.y, bottom.y)),
    );
    assert!(!scroll_cue_shows(&window));
    // The drag leaves the window, or drops: it stops.
    outside_step(&window, bottom);
    run_for(300);
    assert!(scroll_cue_shows(&window));
    window.invoke_drag_gone();
    assert!(!scroll_cue_shows(&window));
    // A step that was due may still go; then none.
    run_for(30);
    let steps = asked.get();
    run_for(1000);
    assert_eq!(asked.get(), steps);
    // Nothing scrolls under a drag that a dialog over the window takes from it.
    window.set_dialog(DialogKind::Confirm);
    outside_step(&window, bottom);
    assert!(!scroll_cue_shows(&window));
    window.set_dialog(DialogKind::None);
    window.invoke_drag_gone();

    // The tree, at its bottom and its top.
    let home = VPath::local(std::env::temp_dir().join("home")).expect("a local path");
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots((0..60).map(|i| (format!("r{i:02}"), home.clone())));
    tree_rows.sync(&tree, &[]);
    let (top, bottom) = top_and_bottom(&element_of(&window, "Sidebar::list", false));
    assert!(shows(&window, "r00"));
    assert!(!shows(&window, "r59"));
    outside_step(&window, bottom);
    run_for(6000);
    assert!(shows(&window, "r59"));
    assert!(!shows(&window, "r00"));
    outside_step(&window, top);
    run_for(6000);
    assert!(shows(&window, "r00"));
    window.invoke_drag_gone();
    assert!(!scroll_cue_shows(&window));
}

#[test]
fn the_tree_is_not_looked_at_while_a_drag_of_the_window_is_under_way() {
    let (window, calls, _tree) = drop_window();
    let x_txt = centre_of(&window, "x.txt", AccessibleRole::ListItem);
    let backup = centre_of(&window, "백업", AccessibleRole::ListItem);
    let documents = centre_of(&window, "문서", AccessibleRole::ListItem);
    assert_eq!(
        found_at(&window, documents),
        Some(DropSpot::Tree { tree: 0, row: 1 })
    );
    // While a drag of rows is under way, the pointer move that finds the tree's row would be a
    // step of that drag (a hover over the tree): none goes to the window, and the tree's rows
    // give nothing. The lists are found as ever.
    drag_to(&window, x_txt, backup);
    assert!(window.global::<DragPointer<'_>>().get_over());
    calls.checks.borrow_mut().clear();
    assert_eq!(found_at(&window, documents), None);
    assert_eq!(
        found_at(&window, backup),
        Some(DropSpot::Pane {
            side: 1,
            row: Some(0)
        })
    );
    assert!(calls.checks.borrow().is_empty());
    pointer(&window, "release", backup);
    calls.drops.borrow_mut().clear();
    assert!(!window.global::<DragPointer<'_>>().get_over());
    assert_eq!(
        found_at(&window, documents),
        Some(DropSpot::Tree { tree: 0, row: 1 })
    );
}

/// A main window of the size the demo is judged at, with the left pane listing `names`.
fn narrow_window(names: &[&str]) -> (MainWindow, Pane, PaneModels) {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let pane = listed_pane(
        names
            .iter()
            .map(|name| entry(name, EntryKind::File, 10))
            .collect(),
    );
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    (window, pane, models)
}

/// The middle of `element`, in the window.
fn middle(element: &ElementHandle) -> (f32, f32) {
    let (at, size) = (element.absolute_position(), element.size());
    (at.x + size.width / 2.0, at.y + size.height / 2.0)
}

#[test]
fn the_rows_start_with_checkboxes_that_select_at_900_by_560() {
    let (window, mut pane, models) = narrow_window(&["a.txt", "b.txt", "c.txt"]);
    // The panes both have a head: the left pane's is the one that lies farthest left.
    let boxes = |label: &str| {
        let mut found = labelled(&window, label, AccessibleRole::Checkbox);
        found.sort_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x));
        found
    };
    // Off: no checkbox anywhere, and the rows are as they were.
    assert!(boxes("a.txt 선택").is_empty());
    assert!(boxes("모든 항목 선택").is_empty());

    window.set_checkbox_select(true);
    for name in ["a.txt", "b.txt", "c.txt"] {
        assert_eq!(boxes(&format!("{name} 선택")).len(), 1, "{name}");
    }
    let head = boxes("모든 항목 선택");
    assert_eq!(head.len(), 2, "one for each pane");
    assert_eq!(head[0].accessible_checked(), Some(false));

    // A click on a row's checkbox is the checkbox's callback, and no press of the row.
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    {
        let record = Rc::clone(&calls);
        window.on_row_checkbox(move |side, index| {
            record.borrow_mut().push(format!("box {side} {index}"));
        });
        let record = Rc::clone(&calls);
        window.on_all_checkbox(move |side| record.borrow_mut().push(format!("all {side}")));
        let record = Rc::clone(&calls);
        window.on_row_clicked(move |side, index, _, _, _| {
            record.borrow_mut().push(format!("press {side} {index}"));
        });
    }
    let second = boxes("b.txt 선택");
    let (x, y) = middle(&second[0]);
    click_at(&window, x, y);
    assert_eq!(*calls.borrow(), ["box 0 1"]);
    calls.borrow_mut().clear();
    let (x, y) = middle(&head[0]);
    click_at(&window, x, y);
    assert_eq!(*calls.borrow(), ["all 0"]);
    calls.borrow_mut().clear();

    // The marks follow the selection the pane has: a row's, and the head's (all, or part).
    {
        let tab = pane.active_tab_mut();
        let (selection, rows) = tab.selection_mut();
        selection.click(1, rows);
    }
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(boxes("b.txt 선택")[0].accessible_checked(), Some(true));
    assert_eq!(boxes("a.txt 선택")[0].accessible_checked(), Some(false));
    // Part of the rows selected: the head is neither off nor on.
    assert_eq!(window.get_left_pane().select_state, 2);
    assert_eq!(boxes("모든 항목 선택")[0].accessible_checked(), Some(false));
    {
        let tab = pane.active_tab_mut();
        let (selection, rows) = tab.selection_mut();
        selection.select_all(rows);
    }
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(window.get_left_pane().select_state, 1);
    assert_eq!(boxes("모든 항목 선택")[0].accessible_checked(), Some(true));

    // The checkbox leaves room: the name starts to its right, inside the list.
    let name = labelled(&window, "a.txt", AccessibleRole::ListItem);
    assert_eq!(name.len(), 1);
    let first_box = boxes("a.txt 선택");
    assert!(first_box[0].absolute_position().x >= name[0].absolute_position().x);
    // Switched off again, they are gone.
    window.set_checkbox_select(false);
    assert!(boxes("a.txt 선택").is_empty());
    window.hide().expect("hides");
}

#[test]
fn the_icon_views_have_checkboxes_too() {
    let (window, _pane, models) = narrow_window(&["a.txt", "b.txt"]);
    for mode in [ViewMode::MediumIcons, ViewMode::List] {
        let mut pane = listed_pane(vec![
            entry("a.txt", EntryKind::File, 10),
            entry("b.txt", EntryKind::File, 10),
        ]);
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        window.set_checkbox_select(true);
        let boxes = labelled(&window, "b.txt 선택", AccessibleRole::Checkbox);
        assert_eq!(boxes.len(), 1, "{mode:?}");
        let calls = Rc::new(RefCell::new(Vec::<String>::new()));
        let record = Rc::clone(&calls);
        window.on_row_checkbox(move |side, index| {
            record.borrow_mut().push(format!("box {side} {index}"));
        });
        let (x, y) = middle(&boxes[0]);
        click_at(&window, x, y);
        assert_eq!(*calls.borrow(), ["box 0 1"], "{mode:?}");
        window.set_checkbox_select(false);
        assert!(labelled(&window, "b.txt 선택", AccessibleRole::Checkbox).is_empty());
    }
    window.hide().expect("hides");
}

#[test]
fn a_press_is_found_on_a_row_and_below_the_rows_but_not_on_the_heads_or_over_a_dialog() {
    let (window, _pane, _models) = narrow_window(&["a.txt", "b.txt"]);
    let rows = labelled(&window, "b.txt", AccessibleRole::ListItem);
    let (x, y) = middle(&rows[0]);
    let on_row = window.invoke_press_at(x, y);
    assert!(on_row.found && on_row.place == DropPlace::List);
    assert_eq!((on_row.side, on_row.index), (0, 1));
    // Below the last row of the list: the part without rows (index -1), still the list.
    let below = window.invoke_press_at(x, y + 150.0);
    assert!(below.found && below.index == -1, "{below:?}");
    // The heads are not a place to press for a menu.
    let head = labelled(&window, "이름", AccessibleRole::Button);
    assert!(!head.is_empty(), "the details head shows its 이름 cell");
    for head in &head {
        let (hx, hy) = middle(head);
        assert!(!window.invoke_press_at(hx, hy).found, "head at {hx},{hy}");
    }
    // Nor the tab strip, the sidebar or the toolbar.
    assert!(!window.invoke_press_at(x, 4.0).found);
    assert!(
        !window.invoke_press_at(20.0, y).found,
        "the sidebar's rows are no place"
    );
    // Nor a dialog's own place.
    window.set_dialog(DialogKind::Message);
    assert!(!window.invoke_press_at(x, y).found);
    window.hide().expect("hides");
}

#[test]
fn the_ring_of_a_long_press_shows_beside_the_pointer_and_fills() {
    use rf_ui::LongPressRing;
    let (window, _pane, _models) = narrow_window(&["a.txt"]);
    let ring = || ElementHandle::find_by_element_id(&window, "MainWindow::ring").next();
    assert!(ring().is_none(), "no ring without a press");
    let global = window.global::<LongPressRing<'_>>();
    global.set_x(300.0);
    global.set_y(200.0);
    global.set_progress(0.4);
    global.set_shown(true);
    let shown = ring().expect("the ring shows");
    let (at, size) = (shown.absolute_position(), shown.size());
    // Below and to the right of the pointer, whole inside the window.
    assert!(at.x > 300.0 && at.y > 200.0, "{at:?}");
    assert!(at.x + size.width <= 900.0 && at.y + size.height <= 560.0);
    // Near the corner it moves to the pointer's other side, still inside.
    global.set_x(895.0);
    global.set_y(555.0);
    let moved = ring().expect("the ring shows");
    let (at, size) = (moved.absolute_position(), moved.size());
    assert!(
        at.x + size.width <= 900.0 && at.y + size.height <= 560.0,
        "{at:?}"
    );
    assert!(at.x < 895.0 && at.y < 555.0, "{at:?}");
    // It takes no pointer: a click through it reaches the row below.
    let rows = labelled(&window, "a.txt", AccessibleRole::ListItem);
    let (row_x, row_y) = middle(&rows[0]);
    let clicks = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = Rc::clone(&clicks);
    window.on_row_clicked(move |side, index, _, _, _| {
        record.borrow_mut().push(format!("press {side} {index}"));
    });
    global.set_x(row_x - 20.0);
    global.set_y(row_y - 20.0);
    global.set_progress(1.0);
    global.set_shown(true);
    let over = ring().expect("the ring shows");
    let (at, size) = (over.absolute_position(), over.size());
    assert!(
        at.x <= row_x && row_x <= at.x + size.width && at.y <= row_y && row_y <= at.y + size.height,
        "the ring {at:?} {size:?} lies over the row at {row_x},{row_y}"
    );
    click_at(&window, row_x, row_y);
    assert_eq!(*clicks.borrow(), ["press 0 0"]);
    global.set_shown(false);
    assert!(ring().is_none());
    window.hide().expect("hides");
}

#[test]
fn a_menu_asked_for_where_a_press_was_shows_without_a_click() {
    let (window, _pane, _models) = narrow_window(&["a.txt", "b.txt"]);
    let rows = labelled(&window, "b.txt", AccessibleRole::ListItem);
    let (x, y) = middle(&rows[0]);
    // The functions the controller calls for a long press, for the item and the folder.
    window.invoke_show_item_menu_at(0, x, y);
    assert_eq!(window.global::<ItemMenu<'_>>().get_at_x(), x);
    assert_eq!(window.global::<ItemMenu<'_>>().get_at_y(), y);
    window.invoke_show_blank_menu_at(0, x + 5.0, y + 100.0);
    assert_eq!(window.global::<ItemMenu<'_>>().get_at_x(), x + 5.0);
    assert_eq!(window.global::<ItemMenu<'_>>().get_at_y(), y + 100.0);
    window.hide().expect("hides");
}

/// The status line of the pane called `label` as it shows: the one text among the pane's that
/// is made of its parts.
fn status_shown(window: &MainWindow, label: &str, parts: &[String]) -> String {
    let (_, pane) = shown_pane(window, label);
    // The text is the pane's width less 16px at each side, a cell being half of 12px.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a pane is a few hundred pixels wide"
    )]
    let cells = usize::try_from(((pane.width - 32.0) / 6.0).floor() as i64).unwrap_or(0);
    let expected = rf_ui::words::fit_status(parts, cells);
    assert_eq!(
        labelled(window, &expected, AccessibleRole::Text).len(),
        1,
        "the {label}'s status line is {expected:?} for {cells} cells"
    );
    expected
}

#[test]
fn the_status_line_shows_as_many_parts_as_its_pane_holds() {
    let window = window();
    let mut pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("notes.txt", EntryKind::File, 3100),
        entry("설계안.pdf", EntryKind::File, 1_258_291),
        entry("영상.mp4", EntryKind::File, 12_000_000),
    ]);
    {
        let tab = pane.active_tab_mut();
        let generation = tab.generation();
        assert!(tab.apply_space(generation, 212 * 1024 * 1024 * 1024));
        let (selection, rows) = tab.selection_mut();
        selection.click(0, rows);
        selection.toggle(1, rows);
        selection.toggle(2, rows);
    }
    let parts = pane.active_tab().status_parts(None);
    let full = parts.join(" · ");
    assert_eq!(
        full,
        "3개 선택 · 크기 1.2 MB · +폴더 1개 · 항목 4개 · 남은 공간 212 GB"
    );
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));

    // A pane of the default 1280px window holds the whole line.
    assert_eq!(status_shown(&window, "왼쪽 패널", &parts), full);

    // At 900x560 the two panes are narrow: the line loses its last parts, whole ones, and
    // keeps its first (the selection).
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let narrow = status_shown(&window, "왼쪽 패널", &parts);
    assert!(narrow.len() < full.len(), "{narrow}");
    assert!(full.starts_with(&narrow), "{narrow}");
    assert!(narrow.starts_with("3개 선택"), "{narrow}");
    assert!(
        parts.iter().any(|part| narrow.ends_with(part.as_str())),
        "{narrow} ends between two parts"
    );

    // One pane above the other have the whole width each: the whole line again.
    window.set_stacked(true);
    assert_eq!(status_shown(&window, "왼쪽 패널", &parts), full);
}

/// How far the folders of a list are counted is at the right end of its status line, with the button that
/// ends it (META-06). The rest keeps its place, and a row says how large its folder is.
#[test]
fn the_status_line_ends_with_the_count_of_the_folders() {
    let window = window();
    let pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("notes.txt", EntryKind::File, 3100),
    ]);
    let asked = Rc::new(RefCell::new(Vec::new()));
    let noted = Rc::clone(&asked);
    window.on_view_command(move |side, name| noted.borrow_mut().push(format!("{side} {name}")));
    let models = PaneModels::default();
    let mut view = models.view(&pane, true);
    assert_eq!(view.counting, "");
    window.set_left_pane(view.clone());
    let text = |label: &str| {
        let found = labelled(&window, label, AccessibleRole::Text);
        assert_eq!(found.len(), 1, "{label}");
        (found[0].absolute_position(), found[0].size())
    };
    let (before, _) = text("항목 2개");

    view.counting = rf_ui::words::folders_counting(3, 12).into();
    let mut rows: Vec<FileRow> = view.rows.iter().collect();
    rows[0].size = "1.2 GB+".into();
    rows[0].size_spoken = "크기 1.2 GB 이상".into();
    rows[0].size_stale = true;
    rows[0].part = 1.0;
    view.rows = ModelRc::new(slint::VecModel::from(rows));
    window.set_left_pane(view);
    assert_eq!(text("항목 2개").0, before);
    let (at, size) = text("폴더 크기 계산 중 3/12");
    let stop = labelled(&window, "계산 멈추기", AccessibleRole::Button);
    assert_eq!(stop.len(), 1);
    let (shown_at, shown) = shown_pane(&window, "왼쪽 패널");
    let (stop_at, stop_size) = (stop[0].absolute_position(), stop[0].size());
    assert!(at.x > before.x && at.x + size.width <= stop_at.x);
    assert!(stop_at.x + stop_size.width <= shown_at.x + shown.width);
    stop[0].invoke_accessible_default_action();
    assert_eq!(*asked.borrow(), ["0 sizes-stop"]);
    let rows = labelled(&window, "docs", AccessibleRole::ListItem);
    assert_eq!(
        rows[0].accessible_description().as_deref(),
        Some("크기 1.2 GB 이상")
    );
}

/// A row of 되돌리기 기록.
fn history_row(
    title: &str,
    note: &str,
    line: i32,
    index: i32,
    heads_before: i32,
) -> HistoryRowView {
    HistoryRowView {
        head: false,
        title: title.into(),
        time: "14:32".into(),
        note: note.into(),
        next: index == 0,
        enabled: index == 0,
        dimmed: false,
        redo: false,
        button: "되돌리기".into(),
        line,
        index,
        heads_before,
    }
}

fn history_head(title: &str, heads_before: i32) -> HistoryRowView {
    HistoryRowView {
        head: true,
        title: title.into(),
        line: -1,
        heads_before,
        ..HistoryRowView::default()
    }
}

#[test]
fn the_history_group_shows_by_itself_and_opens_to_its_rows() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_history_toggled(move || record.note("toggled"));
    let record = calls.clone();
    window.on_history_run(move |redo, i| record.note(format!("run {redo} {i}")));
    let panel_height =
        |window: &MainWindow| pane_box(window, "작업").map_or(0.0, |(_, size)| size.height);
    // Not a job, not a finished one: the panel takes no room.
    assert!(panel_height(&window) < 1.0);

    // A record in the history gives the panel its head alone.
    window.set_history_title("되돌리기 기록 3개".into());
    assert!(panel_height(&window) > 20.0);
    assert_eq!(
        labelled(&window, "되돌리기 기록 3개", AccessibleRole::Text).len(),
        1
    );
    assert!(labelled(&window, "되돌릴 수 있음 2개", AccessibleRole::Text).is_empty());
    labelled(&window, "펼치기", AccessibleRole::Button)[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["toggled"]);

    // Open: the two lists, each under its head; the button of the first row of each list can
    // be pressed, the others are off.
    let mut redo_row = history_row("이름 바꾸기: x → y", "다음에 다시 실행할 작업", 2, 0, 2);
    redo_row.redo = true;
    redo_row.button = "다시 실행".into();
    let mut dimmed = history_row(
        "복사: c.txt → 백업",
        "그 뒤에 항목이 바뀌어 되돌리지 못할 수 있습니다",
        1,
        1,
        1,
    );
    dimmed.dimmed = true;
    let rows = Rc::new(slint::VecModel::from(vec![
        history_head("되돌릴 수 있음 2개", 0),
        history_row("이름 바꾸기: a.txt → b.txt", "다음에 되돌릴 작업", 0, 0, 1),
        dimmed,
        history_head("다시 실행할 수 있음 1개", 1),
        redo_row,
    ]));
    window.set_history_rows(ModelRc::from(Rc::clone(&rows)));
    window.set_history_heads(2);
    window.set_history_open(true);
    assert_eq!(labelled(&window, "접기", AccessibleRole::Button).len(), 1);
    for text in [
        "되돌릴 수 있음 2개",
        "다시 실행할 수 있음 1개",
        "이름 바꾸기: a.txt → b.txt",
        "다음에 되돌릴 작업",
        "그 뒤에 항목이 바뀌어 되돌리지 못할 수 있습니다",
        "이름 바꾸기: x → y",
    ] {
        assert_eq!(
            labelled(&window, text, AccessibleRole::Text).len(),
            1,
            "{text}"
        );
    }
    // The toolbar has a 되돌리기 too: the rows' are those under the panel's top.
    let (panel_at, _) = shown_pane(&window, "작업");
    let in_panel = |label: &str| -> Vec<ElementHandle> {
        labelled(&window, label, AccessibleRole::Button)
            .into_iter()
            .filter(|button| button.absolute_position().y >= panel_at.y)
            .collect()
    };
    let undo = in_panel("되돌리기");
    assert_eq!(undo.len(), 2);
    assert_eq!(
        undo.iter()
            .map(ElementHandle::accessible_enabled)
            .collect::<Vec<_>>(),
        [Some(true), Some(false)]
    );
    undo[1].invoke_accessible_default_action();
    assert_eq!(calls.take(), Vec::<String>::new());
    undo[0].invoke_accessible_default_action();
    in_panel("다시 실행")[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["run false 0", "run true 0"]);

    // Its rows are in the panel the keys reach: the head and the buttons take the keys' border
    // by place (the head after the jobs' rows, then the rows).
    window.set_panel_line(0);
    window.set_panel_button(0);
    window.invoke_focus_panel();
    assert_eq!(window.get_panel_line(), 0);
}

#[test]
fn a_press_on_a_row_tells_whether_it_is_on_the_name() {
    let window = window();
    let pressed = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&pressed);
    window.on_row_clicked(move |_, i, _, _, on_name| record.borrow_mut().push((i, on_name)));
    let mut pane = listed_pane(vec![
        entry("설계안.pdf", EntryKind::File, 1),
        entry("짧음", EntryKind::File, 1),
    ]);
    let models = PaneModels::default();
    for mode in [ViewMode::Details, ViewMode::List, ViewMode::LargeIcons] {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        let row = labelled(&window, "설계안.pdf", AccessibleRole::ListItem).remove(0);
        let at = row.absolute_position();
        let size = row.size();
        // On the icon (the left of a row, the top of a large icon): not the name.
        let icon = if mode == ViewMode::LargeIcons {
            LogicalPosition::new(at.x + size.width / 2.0, at.y + 20.0)
        } else {
            LogicalPosition::new(at.x + 14.0, at.y + size.height / 2.0)
        };
        pointer(&window, "press", icon);
        pointer(&window, "release", icon);
        // On the name.
        let name = if mode == ViewMode::LargeIcons {
            LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height - 12.0)
        } else {
            LogicalPosition::new(at.x + 60.0, at.y + size.height / 2.0)
        };
        pointer(&window, "press", name);
        pointer(&window, "release", name);
        assert_eq!(pressed.take(), [(0, false), (0, true)], "{mode:?}");
    }
    // In 자세히, past the end of a short name's text, the press is no longer on the name.
    pane.active_tab_mut().set_view(FolderView::default());
    window.set_left_pane(models.view(&pane, true));
    let row = labelled(&window, "짧음", AccessibleRole::ListItem).remove(0);
    let at = row.absolute_position();
    let beside = LogicalPosition::new(at.x + 200.0, at.y + row.size().height / 2.0);
    pointer(&window, "press", beside);
    pointer(&window, "release", beside);
    assert_eq!(pressed.take(), [(1, false)]);
}

#[test]
fn the_visit_history_s_menu_opens_from_back_and_forward_and_its_key() {
    let window = window();
    let calls = Calls::default();
    let rows = Rc::new(slint::VecModel::<VisitEntry>::default());
    window.set_visit_entries(ModelRc::from(Rc::clone(&rows)));
    let model = Rc::clone(&rows);
    let record = calls.clone();
    window.on_visits_asked(move |way| {
        record.note(format!("asked {way}"));
        let line = |title: &str, way: i32, index: i32| VisitEntry {
            title: title.into(),
            way,
            index,
        };
        let lines = match way {
            0 => vec![line("문서 — /home/me", 0, 0), line("me — /home", 0, 1)],
            1 => vec![line("사진 — /home/me", 1, 0)],
            _ => vec![
                line("사진 — /home/me", 1, 0),
                line("작업 — /home/me", -1, 0),
                line("문서 — /home/me", 0, 0),
            ],
        };
        model.set_vec(lines);
    });
    let record = calls.clone();
    window.on_visit_chosen(move |way, index| record.note(format!("chosen {way} {index}")));
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    window.set_can_back(true);
    window.set_can_forward(true);
    ui_bridge::show_shortcuts(&window, Os::Windows);

    // A right click on 뒤로 lists the folders behind; choosing one jumps there.
    let back = labelled(&window, "뒤로", AccessibleRole::Button).remove(0);
    back.mock_single_click(slint::platform::PointerEventButton::Right);
    choose_item(&window, "me — /home");
    assert_eq!(calls.take(), ["asked 0", "chosen 0 1"]);
    // On 앞으로, the folders ahead.
    let forward = labelled(&window, "앞으로", AccessibleRole::Button).remove(0);
    forward.mock_single_click(slint::platform::PointerEventButton::Right);
    choose_item(&window, "사진 — /home/me");
    assert_eq!(calls.take(), ["asked 1", "chosen 1 0"]);
    // From its key, both ways around the current folder, which chooses nothing.
    window.invoke_show_visits_menu(-1);
    choose_item(&window, "작업 — /home/me");
    choose_item(&window, "문서 — /home/me");
    assert_eq!(calls.take(), ["asked -1", "chosen 0 0"]);
    // A long press finds the buttons while they have somewhere to go.
    let at = |button: &ElementHandle| {
        let place = button.absolute_position();
        let size = button.size();
        (place.x + size.width / 2.0, place.y + size.height / 2.0)
    };
    let (x, y) = at(&back);
    assert_eq!(window.invoke_visits_button_at(x, y), 0);
    let (fx, fy) = at(&forward);
    assert_eq!(window.invoke_visits_button_at(fx, fy), 1);
    assert_eq!(window.invoke_visits_button_at(x, y + 200.0), -1);
    window.set_can_back(false);
    assert_eq!(window.invoke_visits_button_at(x, y), -1);
    // The tooltip's key: the buttons say Alt+↓ is the menu's.
    let shown = window.global::<rf_ui::Shortcuts<'_>>();
    assert_eq!(shown.get_visits_menu(), "Alt+↓");
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    assert_eq!(shown.get_visits_menu(), "⌥⌘↓");
}

#[test]
fn the_folder_s_menu_and_the_item_menu_make_a_new_file() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    // From the keys: the folder's menu, then the item menu.
    window.invoke_show_blank_menu(0);
    choose_item(&window, "새 파일");
    choose_item(&window, "빈 텍스트 파일");
    window.invoke_show_item_menu(0, 0);
    choose_item(&window, "새 파일");
    choose_item(&window, "빈 텍스트 파일");
    assert_eq!(calls.take(), ["new-file", "new-file"]);
}

#[test]
fn the_favorites_menu_and_the_view_menu_say_their_keys_and_settings() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_favorite_command(move |_, i, name| record.note(format!("{i} {name}")));
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    // KEY-03: 열기 of a favorite says the key the tree opens it with.
    for (os, title) in [(Os::Windows, "열기  (Enter)"), (Os::MacOs, "열기  (⌘↓)")] {
        ui_bridge::show_shortcuts(&window, os);
        window.invoke_show_favorite_menu(0, 0, 0);
        choose_item(&window, title);
    }
    assert_eq!(calls.take(), ["0 open", "0 open"]);
    // 보기 ▸ 설정 ▸ 복사와 이동 ▸ 복사·이동 창을 최근 위치의 첫 폴더로 열기 (PICK-05), inside the smallest window.
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    choose_item(&window, "설정");
    choose_item(&window, "복사와 이동");
    let title = "복사·이동 창을 최근 위치의 첫 폴더로 열기";
    let item = ElementHandle::find_by_accessible_label(&window, title)
        .next()
        .expect("the item");
    let end = item.absolute_position().y + item.size().height;
    assert!(end <= 560.0, "the item ends at {end}px of 560");
    choose_item(&window, title);
    assert_eq!(calls.take(), ["toggle-pick-start"]);
}

#[test]
fn the_picker_s_path_field_completes_with_tab_and_the_window_s_key_makes_a_folder() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pick_path_completed(move |text| {
        record.note(format!("complete {text}"));
        // Rust completes a start of a name, waits for one, or has nothing to complete.
        match text.as_str() {
            "/home/me/d" => "/home/me/docs/".into(),
            "/home/me/w" => text,
            _ => SharedString::new(),
        }
    });
    let record = calls.clone();
    window.on_pick_path_edited(move |text| record.note(format!("edited {text}")));
    let record = calls.clone();
    window.on_pick_key(move |text, ctrl, shift, _, _| {
        let taken = ctrl && shift && text.to_lowercase() == "n";
        if taken {
            record.note("new folder key");
        }
        taken
    });
    let record = calls.clone();
    window.on_pick_filter_edited(move |text| record.note(format!("filter {text}")));
    window.set_pick_view(pick_view());
    window.set_dialog(DialogKind::Pick);
    let path = || labelled(&window, "대상 경로", AccessibleRole::TextInput).remove(0);
    path().set_accessible_value("/home/me/d");
    // Tab completes the name in the field; once more, there is nothing to complete after the
    // separator, and Tab goes on to the next stop (새 폴더, which Space presses: no field).
    path().invoke_accessible_default_action();
    path().mock_single_click(slint::platform::PointerEventButton::Left);
    calls.take();
    press(&window, Key::Tab);
    assert_eq!(path().accessible_value().as_deref(), Some("/home/me/docs/"));
    press(&window, Key::Tab);
    chord(&window, &["x"]);
    assert_eq!(
        calls.take(),
        ["complete /home/me/d", "complete /home/me/docs/"]
    );
    assert_eq!(path().accessible_value().as_deref(), Some("/home/me/docs/"));
    // While Rust waits for the names, Tab stays in the field, which gets them later.
    path().set_accessible_value("/home/me/w");
    path().mock_single_click(slint::platform::PointerEventButton::Left);
    calls.take();
    press(&window, Key::Tab);
    window.invoke_fill_pick_path("/home/me/work/".into());
    slint::platform::update_timers_and_animations();
    assert_eq!(path().accessible_value().as_deref(), Some("/home/me/work/"));
    chord(&window, &["y"]);
    assert_eq!(
        calls.take(),
        ["complete /home/me/w", "edited /home/me/work/y"]
    );
    // Ctrl+Shift+N, the window's key for a new folder, reaches Rust from the picker (PICK-04),
    // and 새 폴더 says it (KEY-03).
    chord(
        &window,
        &[&special(Key::Control), &special(Key::Shift), "N"],
    );
    assert_eq!(calls.take(), ["new folder key"]);
    ui_bridge::show_shortcuts(&window, Os::Windows);
    // The toolbar's, under the picker, and the picker's own.
    let buttons = labelled(&window, "새 폴더", AccessibleRole::Button);
    assert_eq!(buttons.len(), 2);
    for button in buttons {
        assert_eq!(
            button.accessible_description().as_deref(),
            Some("Ctrl+Shift+N")
        );
    }
}

/// The visit history's menus (NAV-04), of one way and of the key, with as many lines as Rust gives,
/// end inside a 900x560 window: at 보통 and 100 % whole, first line to last; at the largest look
/// (넉넉하게, 130 %), where they scroll, inside it (`menus_fit`), in Korean and in English. The app
/// draws them on every system (THEME-07), so this is where each system shows them.
#[test]
fn the_visit_history_s_menus_fit_the_smallest_window_in_both_languages() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    // The toolbar leaves out what does not fit (the app's name, where the font is wide) before the
    // buttons are looked for: they move with it.
    slint::platform::update_timers_and_animations();
    let rows = Rc::new(slint::VecModel::<VisitEntry>::default());
    window.set_visit_entries(ModelRc::from(Rc::clone(&rows)));
    let model = Rc::clone(&rows);
    // As many lines as Rust gives at most: fifteen one way (rf_ui::history::HISTORY_MENU), and
    // from the key seven ahead, the current folder and seven behind.
    window.on_visits_asked(move |way| {
        let line = |title: String, way: i32, index: i32| VisitEntry {
            title: title.into(),
            way,
            index,
        };
        let lines: Vec<VisitEntry> = match way {
            0 | 1 => (0..15)
                .map(|i| line(format!("폴더 {way}-{i:02} — /home/me"), way, i))
                .collect(),
            _ => (0..7)
                .rev()
                .map(|i| line(format!("앞 {i} — /home/me"), 1, i))
                .chain([line("지금 — /home/me".to_owned(), -1, 0)])
                .chain((0..7).map(|i| line(format!("뒤 {i} — /home/me"), 0, i)))
                .collect(),
        };
        model.set_vec(lines);
    });
    window.set_can_back(true);
    window.set_can_forward(true);
    assert_eq!(rf_ui::history::HISTORY_MENU, 15);
    assert_eq!(2 * rf_ui::history::HISTORY_KEY_MENU + 1, 15);
    let line =
        |title: &str| menu_item(&window, title).unwrap_or_else(|| panic!("the menu shows {title}"));
    // The menu shows whole: its first line and its last inside the window.
    let whole = |first: &str, last: &str| {
        let top = line(first).absolute_position().y;
        let shown = line(last);
        let end = shown.absolute_position().y + shown.size().height;
        assert!(top >= 0.0, "{first} starts at {top}px, above the window");
        assert!(end <= 560.0, "{last} ends at {end}px of 560");
    };
    let button = |name: &str| labelled(&window, name, AccessibleRole::Button).remove(0);
    for (way, name) in [(0, "뒤로"), (1, "앞으로")] {
        button(name).mock_single_click(slint::platform::PointerEventButton::Right);
        whole(
            &format!("폴더 {way}-00 — /home/me"),
            &format!("폴더 {way}-14 — /home/me"),
        );
        press(&window, Key::Escape);
    }
    window.invoke_show_visits_menu(-1);
    whole("앞 6 — /home/me", "뒤 6 — /home/me");
    press(&window, Key::Escape);

    window.set_density(2);
    window.set_font_scale(130);
    for lang in [Lang::Ko, Lang::En] {
        ui_bridge::speak_in(&window, &Localizer::new(lang));
        slint::platform::update_timers_and_animations();
        for way in [0, 1, -1] {
            window.invoke_show_visits_menu(way);
            menus_fit(&window, &format!("{lang:?} the visits' menu {way}"), 1);
            press(&window, Key::Escape);
        }
        // Without the toolbar, at the window's top left corner.
        window.set_show_toolbar(false);
        window.invoke_show_visits_menu(-1);
        menus_fit(
            &window,
            &format!("{lang:?} the visits' menu without the toolbar"),
            1,
        );
        press(&window, Key::Escape);
        window.set_show_toolbar(true);
    }
}

/// A window state whose panes show `a` and `b` of the temporary folder, the place 임시 (that
/// folder) in the sidebar, the trees in `mode`, each tree that shows listed (a, b and c) and on
/// its pane's folder; and a window that shows it as the controller does.
fn trees_window(mode: TreeMode) -> (MainWindow, AppState, [Rc<TreeRows>; 2]) {
    let window = window();
    let base = std::env::temp_dir();
    let at = |name: &str| VPath::local(base.join(name)).expect("a local path");
    let temp = VPath::local(&base).expect("a local path");
    let (mut state, effects) = AppState::new(at("a"), at("b"), None);
    for effect in effects {
        let Effect::Load(request) = effect else {
            panic!("a listing: {effect:?}");
        };
        state.loaded(LoadEvent::Listed {
            generation: request.generation,
            entries: Vec::new(),
        });
    }
    let mut effects = state.set_places(&[Place {
        label: "임시".to_owned(),
        path: temp,
        kind: PlaceKind::Drive,
        space: None,
        ejects: None,
    }]);
    effects.extend(state.set_tree_mode(mode));
    effects.extend(state.follow_active());
    list_trees(&mut state, &effects);
    let rows = [Rc::new(TreeRows::default()), Rc::new(TreeRows::default())];
    window.set_tree(ModelRc::from(Rc::clone(&rows[0])));
    window.set_right_tree(ModelRc::from(Rc::clone(&rows[1])));
    window.set_show_tree(mode != TreeMode::Hidden);
    window.set_tree_per_pane(mode == TreeMode::PerPane);
    show_trees(&state, &rows);
    (window, state, rows)
}

/// The folder that the stick `name` is mounted at.
fn stick_at(name: &str) -> VPath {
    VPath::local(std::env::temp_dir().join(name)).expect("a local path")
}

/// What a look at the drives finds: the one of `trees_window` and `sticks`, of which `came` are new.
fn sticks_found(sticks: &[&str], came: &[&str]) -> FoundPlaces {
    let drive = |name: &str, path: VPath, ejects: Option<DiskId>| Place {
        label: name.to_owned(),
        path,
        kind: PlaceKind::Drive,
        space: None,
        ejects,
    };
    let base = VPath::local(std::env::temp_dir()).expect("a local path");
    let sticks = sticks.iter();
    let sticks = sticks.map(|name| drive(name, stick_at(name), Some(DiskId::new(*name))));
    FoundPlaces {
        all: std::iter::once(drive("임시", base, None))
            .chain(sticks)
            .collect(),
        came: came.iter().map(|name| stick_at(name)).collect(),
        pulled: Vec::new(),
    }
}

/// A disk that comes while the app runs (NAV-16): its row comes into the sidebar, where what is open stays
/// so. A press that began on the button of another row is none on the row that came in its place.
#[test]
fn a_disk_that_comes_has_its_row_and_closes_nothing() {
    let (window, mut state, rows) = trees_window(TreeMode::Shared);
    let listed = || -> Vec<String> {
        let rows = window
            .root_element()
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all();
        let trees = rows
            .iter()
            .filter(|row| row.accessible_expandable().is_some());
        trees
            .filter_map(ElementHandle::accessible_label)
            .map(Into::into)
            .collect()
    };
    state.places_found(&sticks_found(&["USB"], &["USB"]));
    show_trees(&state, &rows);
    assert_eq!(listed(), ["임시", "a", "b", "c", "USB"]);

    let ejected = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&ejected);
    window.on_eject_pressed(move |_, row| record.borrow_mut().push(row));
    let button = centre_of(&window, "꺼내기", AccessibleRole::Button);
    pointer(&window, "move", button);
    pointer(&window, "press", button);
    state.places_found(&sticks_found(&["CARD", "USB"], &["CARD"]));
    show_trees(&state, &rows);
    assert_eq!(listed(), ["임시", "a", "b", "c", "CARD", "USB"]);
    pointer(&window, "release", button);
    assert_eq!(ejected.borrow().as_slice(), [0; 0], "neither of them");
}

/// The notice of a disk that came takes no keys, and its button opens the disk. It has none once the disk
/// is gone again.
#[test]
fn the_notice_of_a_disk_that_came_opens_it() {
    let (window, mut state, rows) = trees_window(TreeMode::Shared);
    let keys = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&keys);
    window.on_key(move |text, _, _, _, _, _| {
        record.borrow_mut().push(text.to_string());
        true
    });
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&clicked);
    window.on_notice_action(move |token| record.borrow_mut().push(token));
    let buttons = || {
        let mut buttons = labelled(&window, "열기", AccessibleRole::Button);
        buttons.retain(|button| button.accessible_enabled() != Some(false));
        buttons
    };
    let comes = |state: &mut AppState| {
        state.places_found(&sticks_found(&["USB"], &["USB"]));
        show_trees(state, &rows);
        let effects = state.disks_came(&[stick_at("USB")]);
        let told = effects.into_iter().find_map(|effect| match effect {
            Effect::Toast {
                token,
                text,
                action,
                ..
            } => Some((token, text, action)),
            _ => None,
        });
        let (token, text, action) = told.expect("a notice");
        let shown = i32::try_from(token).expect("a small number");
        window.invoke_show_toast(text.into(), action.into(), shown);
        window.set_notice_action_live(state.toast_button_live());
        token
    };
    assert!(buttons().is_empty());
    let _ = comes(&mut state);
    let said = || labelled(&window, "‘USB’을(를) 연결했습니다", AccessibleRole::Text);
    assert!(!said().is_empty());
    assert_eq!(buttons().len(), 1);
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: "x".into() });
    assert_eq!(keys.borrow().as_slice(), ["x"], "the panes have the keys");
    state.places_found(&FoundPlaces {
        pulled: vec![stick_at("USB")],
        ..sticks_found(&[], &[])
    });
    window.set_notice_action_live(state.toast_button_live());
    assert!(buttons().is_empty());

    let token = comes(&mut state);
    buttons().remove(0).invoke_accessible_default_action();
    assert_eq!(clicked.borrow().len(), 1);
    assert_eq!(u64::try_from(clicked.borrow()[0]), Ok(token));
    let effects = state.toast_clicked(token);
    let asked = effects.iter().find_map(|effect| match effect {
        Effect::Load(request) => Some(&request.path),
        _ => None,
    });
    assert_eq!(asked, Some(&stick_at("USB")));
}

/// Lists, with a, b and c, the folders the trees ask for in `effects`.
fn list_trees(state: &mut AppState, effects: &[Effect]) {
    for effect in effects {
        if let Effect::LoadChildren(request) = effect {
            state.loaded(LoadEvent::Listed {
                generation: request.generation,
                entries: ["a", "b", "c"]
                    .map(|name| entry(name, EntryKind::Dir, 0))
                    .to_vec(),
            });
        }
    }
}

/// The rows of both trees, as the controller's redraw makes them.
fn show_trees(state: &AppState, rows: &[Rc<TreeRows>; 2]) {
    for (tree, rows) in rows.iter().enumerate() {
        rows.sync(&state.trees()[tree], state.places());
    }
}

/// The lists of the folder trees that show, from left to right: where each is across, the
/// label of its row that is selected (its pane's folder), and how many rows of folders it has.
fn shown_trees(window: &MainWindow) -> Vec<(f32, String, usize)> {
    let mut lists: Vec<(f32, f32)> = labelled(window, "폴더 트리", AccessibleRole::List)
        .iter()
        .map(|list| (list.absolute_position().x, list.size().width))
        .collect();
    lists.sort_by(|a, b| a.0.total_cmp(&b.0));
    let rows = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all();
    lists
        .iter()
        .map(|&(x, width)| {
            let inside: Vec<&ElementHandle> = rows
                .iter()
                .filter(|row| {
                    let at = row.absolute_position().x;
                    at >= x && at < x + width && row.accessible_expandable().is_some()
                })
                .collect();
            let selected = inside
                .iter()
                .find(|row| row.accessible_item_selected() == Some(true))
                .and_then(|row| row.accessible_label())
                .map(|label| label.to_string())
                .unwrap_or_default();
            (x, selected, inside.len())
        })
        .collect()
}

#[test]
fn each_pane_s_own_tree_shows_beside_it_and_follows_it() {
    let (window, mut state, rows) = trees_window(TreeMode::PerPane);
    let (left_at, left) = shown_pane(&window, "왼쪽 패널");
    let (right_at, _) = shown_pane(&window, "오른쪽 패널");

    // Two trees, each at the left of its pane, each on its pane's folder.
    let trees = shown_trees(&window);
    assert_eq!(trees.len(), 2, "{trees:?}");
    assert!(trees[0].0 < left_at.x, "{trees:?}");
    assert!(
        trees[1].0 > left_at.x + left.width && trees[1].0 < right_at.x,
        "{trees:?}"
    );
    assert_eq!((trees[0].1.as_str(), trees[0].2), ("a", 4));
    assert_eq!((trees[1].1.as_str(), trees[1].2), ("b", 4));
    // The panes keep room for their lists: about as wide as each other, their trees beside.
    let (_, right) = shown_pane(&window, "오른쪽 패널");
    assert!((left.width - right.width).abs() < 2.0, "{left:?} {right:?}");
    assert!(left.width >= 200.0);

    // The right pane goes to c: its tree follows, the left one stays on a, though the right
    // pane has the keys now.
    state.activate(1);
    let c = VPath::local(std::env::temp_dir().join("c")).expect("a local path");
    let mut effects = state.go_to(c);
    effects.extend(state.follow_active());
    list_trees(&mut state, &effects);
    show_trees(&state, &rows);
    let trees = shown_trees(&window);
    assert_eq!(trees[0].1, "a");
    assert_eq!(trees[1].1, "c");
    // The left tree closes its place: the right one stays open.
    state.toggle_tree_row(0, 0);
    show_trees(&state, &rows);
    let trees = shown_trees(&window);
    assert_eq!((trees[0].2, trees[1].2), (1, 4), "{trees:?}");

    // A click on a row of the right pane's tree names that tree.
    let clicks = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&clicks);
    window.on_tree_clicked(move |tree, index| record.borrow_mut().push((tree, index)));
    let row = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .filter(|row| row.accessible_label().as_deref() == Some("b"))
        .max_by(|a, b| a.absolute_position().x.total_cmp(&b.absolute_position().x))
        .expect("the right tree's b");
    row.invoke_accessible_default_action();
    assert_eq!(clicks.borrow().as_slice(), [(1, 2)]);

    // One pane, the right one: its own tree with it, at the left of the room.
    window.set_dual_pane(false);
    window.set_right_pane(PaneView {
        active: true,
        ..PaneView::default()
    });
    let trees = shown_trees(&window);
    assert_eq!(trees.len(), 1, "{trees:?}");
    assert_eq!(trees[0].1, "c");
    let (alone_at, _) = shown_pane(&window, "오른쪽 패널");
    assert!(trees[0].0 < alone_at.x);
    assert!(trees[0].0 < left_at.x);
}

#[test]
fn the_shared_tree_shows_at_the_left_on_the_active_pane_s_folder_and_none_while_hidden() {
    let (window, mut state, rows) = trees_window(TreeMode::Shared);
    let (left_at, _) = shown_pane(&window, "왼쪽 패널");
    let trees = shown_trees(&window);
    assert_eq!(trees.len(), 1, "{trees:?}");
    assert!(trees[0].0 < left_at.x);
    assert_eq!(trees[0].1, "a");
    // It follows the pane with the keys.
    state.activate(1);
    let effects = state.follow_active();
    list_trees(&mut state, &effects);
    show_trees(&state, &rows);
    assert_eq!(shown_trees(&window)[0].1, "b");
    // Each pane's own, then none: the window follows the mode it is told.
    window.set_tree_per_pane(true);
    assert_eq!(shown_trees(&window).len(), 2);
    window.set_show_tree(false);
    assert_eq!(shown_trees(&window), Vec::new());
    let (wide_at, _) = shown_pane(&window, "왼쪽 패널");
    assert!(wide_at.x < left_at.x - 200.0, "{wide_at:?} {left_at:?}");
}

#[test]
fn f6_takes_the_keys_to_the_tree_rust_names_and_one_that_goes_gives_them_to_the_panes() {
    let (window, _state, _rows) = trees_window(TreeMode::PerPane);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_tree_key(move |tree, _, _, _, _, _| {
        record.note(format!("tree {tree}"));
        true
    });
    let record = calls.clone();
    window.on_key(move |_, _, _, _, _, _| {
        record.note("key");
        true
    });
    for tree in [0, 1] {
        window.invoke_focus_tree(tree);
        press(&window, Key::DownArrow);
        assert_eq!(calls.take(), [format!("tree {tree}")]);
    }
    // The right pane's tree goes (one pane, the left one) while it has the keys: the panes
    // take them.
    window.set_dual_pane(false);
    settle();
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
    // A tree that does not show takes none.
    window.invoke_focus_tree(1);
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["key"]);
    // The shared tree is tree 0 too.
    window.set_tree_per_pane(false);
    window.invoke_focus_tree(0);
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), ["tree 0"]);
}

/// In an archive, where no folder is made, 압축 풀기 takes the place of 새 폴더 with its key.
#[test]
fn the_toolbar_unpacks_in_an_archive() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    ui_bridge::show_shortcuts(&window, Os::Windows);
    let there = |label: &str| labelled(&window, label, AccessibleRole::Button);
    assert!(there("압축 풀기").is_empty());
    let place = centre_of(&window, "새 폴더", AccessibleRole::Button);

    window.set_in_archive(true);
    assert!(there("새 폴더").is_empty());
    let keys = there("압축 풀기")[0].accessible_description();
    assert_eq!(keys.as_deref(), Some("Ctrl+Shift+X"));
    let unpack = centre_of(&window, "압축 풀기", AccessibleRole::Button);
    assert!((unpack.y - place.y).abs() < 1.0);
    click_at(&window, unpack.x, unpack.y);
    assert_eq!(calls.take(), ["unpack"]);

    window.set_in_archive(false);
    click_at(&window, place.x, place.y);
    assert_eq!(calls.take(), ["new-folder"]);
}

#[test]
fn a_hidden_toolbar_leaves_the_panes_their_path_rows_and_the_view_menu_its_key() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let (shown_at, shown) = shown_pane(&window, "왼쪽 패널");
    assert!(!labelled(&window, "뒤로", AccessibleRole::Button).is_empty());
    let paths = || labelled(&window, "경로", AccessibleRole::Groupbox).len();
    assert_eq!(paths(), 2);

    window.set_show_toolbar(false);

    // Its buttons go, the filter box too; the panes take the room, their path rows stay.
    for button in ["뒤로", "앞으로", "위로", "새 폴더", "보기", "선택"] {
        assert!(
            labelled(&window, button, AccessibleRole::Button).is_empty(),
            "{button}"
        );
    }
    assert!(labelled(&window, "이 폴더에서 거르기", AccessibleRole::TextInput).is_empty());
    let (hidden_at, hidden) = shown_pane(&window, "왼쪽 패널");
    assert!(
        hidden_at.y < shown_at.y - 40.0,
        "{hidden_at:?} {shown_at:?}"
    );
    assert!(hidden.height > shown.height + 40.0);
    assert_eq!(paths(), 2);
    // F10 opens the 보기 menu all the same (at the top of the window), where 툴바 brings the
    // toolbar back.
    window.invoke_show_view_menu();
    choose_item(&window, "툴바");
    assert_eq!(calls.take(), ["toggle-toolbar"]);
    // Rust sets it back from its state; shown, everything is where it was.
    window.set_show_toolbar(true);
    assert!(!labelled(&window, "뒤로", AccessibleRole::Button).is_empty());
    assert_eq!(shown_pane(&window, "왼쪽 패널"), (shown_at, shown));
    // A long press where 뒤로 was, while hidden, is no press of it.
    window.set_show_toolbar(false);
    let back = shown_at.x.min(40.0);
    assert_eq!(window.invoke_visits_button_at(back, 30.0), -1);
}

#[test]
fn the_folder_s_menu_gives_the_pointer_a_way_back_to_a_hidden_toolbar() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let offered = || {
        ElementHandle::find_by_accessible_label(&window, "툴바 보이기")
            .next()
            .is_some()
    };
    // While the toolbar shows, the folder's menu (a right click on the list's empty part, or
    // its key) does not offer it.
    window.invoke_show_blank_menu(0);
    assert!(!offered());
    press(&window, Key::Escape);
    // Hidden, the menu ends with 툴바 보이기, which asks Rust to show it again: in either pane.
    // (The window tells the menus as its change handlers run, before the next event.)
    window.set_show_toolbar(false);
    slint::platform::update_timers_and_animations();
    for side in [0, 1] {
        window.invoke_show_blank_menu(side);
        assert!(offered(), "pane {side}");
        choose_item(&window, "툴바 보이기");
        assert_eq!(calls.take(), ["toggle-toolbar"], "pane {side}");
    }
    // Shown again (Rust sets it back), the item goes.
    window.set_show_toolbar(true);
    slint::platform::update_timers_and_animations();
    window.invoke_show_blank_menu(0);
    assert!(!offered());
    press(&window, Key::Escape);
}

/// The thumbnails' size sliders of the panes' status bars that show (a hidden one has no room),
/// with the value each shows.
fn shown_size_sliders(window: &MainWindow) -> Vec<String> {
    labelled(window, "썸네일 크기", AccessibleRole::Slider)
        .into_iter()
        .filter(|slider| slider.size().width > 0.0)
        .map(|slider| {
            assert_eq!(slider.accessible_enabled(), Some(true));
            slider.accessible_value().unwrap_or_default().to_string()
        })
        .collect()
}

/// A window whose left pane lists two pictures, and a way to show it in a mode.
fn slider_window() -> (MainWindow, impl FnMut(ViewMode)) {
    let window = window();
    let models = PaneModels::default();
    let mut pane = listed_pane(vec![
        entry("a.png", EntryKind::File, 10),
        entry("b.png", EntryKind::File, 20),
    ]);
    let weak = window.as_weak();
    let show = move |mode| {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        weak.unwrap().set_left_pane(models.view(&pane, true));
        run_for(60);
    };
    (window, show)
}

#[test]
fn the_size_slider_shows_only_in_the_thumbnail_view_at_its_size() {
    let (window, mut show) = slider_window();
    for mode in ViewMode::ALL {
        show(mode);
        let wanted: Vec<String> = match mode {
            ViewMode::Thumbnails { size } => vec![size.to_string()],
            _ => Vec::new(),
        };
        assert_eq!(shown_size_sliders(&window), wanted, "{mode:?}");
        // A hidden one takes no input.
        for slider in labelled(&window, "썸네일 크기", AccessibleRole::Slider) {
            if slider.size().width <= 0.0 {
                assert_eq!(slider.accessible_enabled(), Some(false), "{mode:?}");
            }
        }
    }
    // It shows the size the view has, as that changes elsewhere (Ctrl+wheel, a pinch).
    show(ViewMode::thumbnails(300));
    assert_eq!(shown_size_sliders(&window), ["300"]);
    show(ViewMode::thumbnails(120));
    assert_eq!(shown_size_sliders(&window), ["120"]);
}

/// The keys of the size slider reach it from the 보기 menu: 보기 방식 ▸ 썸네일 크기 조절.
fn focus_size_slider(window: &MainWindow) {
    window.invoke_show_view_menu();
    choose_item(window, "보기 방식");
    choose_item(window, "썸네일 크기 조절");
    run_for(60);
}

#[test]
fn the_size_slider_takes_the_keys_from_the_view_menu_and_gives_them_back() {
    let (window, mut show) = slider_window();
    show(ViewMode::thumbnails(120));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_thumb_size_changed(move |side, size| record.note(format!("{side} {size}")));
    let record = calls.clone();
    window.on_size_key(move |text, _, _, _, _| {
        record.note(format!("size-key {}", text.escape_unicode()));
        true
    });
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {}", text.escape_unicode()));
        true
    });
    let record = calls.clone();
    window.on_view_command(move |side, name| record.note(format!("view {side} {name}")));
    let listed = |key: Key| vec![format!("key {}", special(key).escape_unicode())];
    // Before: the arrows are the list's.
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), listed(Key::RightArrow));
    // The keyboard's way there: 보기 ▸ 보기 방식 ▸ 썸네일 크기 조절 (F10, ↑↓ → Enter).
    focus_size_slider(&window);
    assert_eq!(calls.take(), ["view 0 focus-size"]);
    // → ← step it by 16 px, ↑ ↓ too, PageUp and PageDown by 64, Home and End to its ends; the
    // list's keys do not see them.
    for (key, wanted) in [
        (Key::RightArrow, 136),
        (Key::RightArrow, 152),
        (Key::LeftArrow, 136),
        (Key::UpArrow, 152),
        (Key::DownArrow, 136),
        (Key::PageUp, 200),
        (Key::PageDown, 136),
        (Key::End, 512),
        (Key::Home, 64),
    ] {
        press(&window, key);
        assert_eq!(calls.take(), [format!("0 {wanted}")], "{key:?}");
    }
    // Past an end it stays.
    press(&window, Key::LeftArrow);
    assert_eq!(calls.take(), Vec::<String>::new());
    // Another key is Rust's to judge (here it says it used it: a key of the rows).
    press(&window, Key::Delete);
    assert_eq!(
        calls.take(),
        [format!(
            "size-key {}",
            special(Key::Delete).escape_unicode()
        )]
    );
    // Esc gives the keys back to the list, and so does Tab.
    for key in [Key::Escape, Key::Tab] {
        focus_size_slider(&window);
        calls.take();
        press(&window, key);
        assert_eq!(calls.take(), Vec::<String>::new(), "{key:?}");
        press(&window, Key::RightArrow);
        assert_eq!(calls.take(), listed(Key::RightArrow), "{key:?}");
    }
    // The view going while the slider has the keys gives them to the list.
    focus_size_slider(&window);
    calls.take();
    show(ViewMode::Details);
    press(&window, Key::DownArrow);
    assert_eq!(calls.take(), listed(Key::DownArrow));
    // Outside the thumbnail view the menu's item does nothing.
    focus_size_slider(&window);
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Escape);
    press(&window, Key::Escape);
}

/// Whether `text` is a modifier key's own press (the tests below tell only the others).
fn is_modifier(text: &str) -> bool {
    [Key::Alt, Key::Control, Key::Shift, Key::Meta]
        .into_iter()
        .any(|key| special(key) == text)
}

#[test]
fn the_size_slider_leaves_the_modified_arrows_to_the_window_and_a_press_gives_the_keys_back() {
    let (window, mut show) = slider_window();
    show(ViewMode::thumbnails(120));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_thumb_size_changed(move |side, size| record.note(format!("{side} {size}")));
    // As the controller judges them (`Controller::size_key`): a key of the rows is used there.
    let record = calls.clone();
    window.on_size_key(move |text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        let used = rf_ui::keys::command_for(&text, mods, Os::Windows)
            .is_some_and(|command| command.acts_on_rows());
        if !is_modifier(&text) {
            record.note(format!("size-key {} {used}", text.escape_unicode()));
        }
        used
    });
    let record = calls.clone();
    window.on_key(move |text, ctrl, _, alt, _, _| {
        if !is_modifier(&text) {
            record.note(format!("key {} {ctrl} {alt}", text.escape_unicode()));
        }
        true
    });
    let arrow = |key: Key| special(key).escape_unicode().to_string();
    focus_size_slider(&window);
    calls.take();
    // Alt+← is the window's 뒤로 (macOS ⌘←): it goes on to the window, and the slider stays.
    chord(&window, &[&special(Key::Alt), &special(Key::LeftArrow)]);
    assert_eq!(
        calls.take(),
        [
            format!("size-key {} false", arrow(Key::LeftArrow)),
            format!("key {} false true", arrow(Key::LeftArrow))
        ]
    );
    // Ctrl+→ (the list's cursor alone) is a key of the rows: nothing, and the slider stays.
    chord(
        &window,
        &[&special(Key::Control), &special(Key::RightArrow)],
    );
    assert_eq!(
        calls.take(),
        [format!("size-key {} true", arrow(Key::RightArrow))]
    );
    // Without a modifier the arrows still move it: it kept the keys.
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["0 136"]);
    // A press of the pointer on it, while the menu gave it the keys, keeps them there.
    let slider = || {
        labelled(&window, "썸네일 크기", AccessibleRole::Slider)
            .into_iter()
            .find(|slider| slider.size().width > 0.0)
            .expect("the left pane's slider")
    };
    slider().mock_single_click(slint::platform::PointerEventButton::Left);
    run_for(60);
    calls.take();
    press(&window, Key::RightArrow);
    assert_eq!(calls.take().len(), 1, "the slider moved");
    // Back in the list, a press of the pointer moves it (here from its end to its middle), and
    // the keys come back to the list as the press ends.
    press(&window, Key::End);
    press(&window, Key::Escape);
    calls.take();
    slider().mock_single_click(slint::platform::PointerEventButton::Left);
    run_for(60);
    let moved = calls.take();
    assert!(
        moved.len() == 1 && moved[0].starts_with("0 "),
        "the press moved it: {moved:?}"
    );
    press(&window, Key::DownArrow);
    assert_eq!(
        calls.take(),
        [format!("key {} false false", arrow(Key::DownArrow))]
    );
}

#[test]
fn a_kind_icon_s_line_grows_with_it_past_the_extra_large_icons() {
    let window = window();
    let lines = window.global::<IconLines<'_>>();
    // Slint draws a path's line in logical pixels, whatever its viewbox: the icon sizes' own
    // lines up to 160 px, then as much wider as the icon is.
    for (size, line) in [
        (18.0, 1.8),
        (48.0, 1.8),
        (64.0, 1.8),
        (96.0, 1.1),
        (159.0, 1.1),
        (160.0, 0.8),
        (192.0, 0.96),
        (320.0, 1.6),
        (512.0, 2.56),
    ] {
        let drawn: f32 = lines.invoke_stroke(size);
        assert!((drawn - line).abs() < 1e-4, "{size}: {drawn}");
    }
}

#[test]
fn switching_views_keeps_the_selection_and_the_cursor_and_the_tiles_tell_three_lines() {
    let window = window();
    let models = PaneModels::default();
    let mut pane = listed_pane(vec![
        entry("docs", EntryKind::Dir, 0),
        entry("notes.txt", EntryKind::File, 3100),
        entry("설계안.pdf", EntryKind::File, 1_258_291),
    ]);
    {
        let tab = pane.active_tab_mut();
        let (selection, rows) = tab.selection_mut();
        selection.click(1, rows);
        selection.toggle(2, rows);
    }
    for mode in ViewMode::ALL
        .into_iter()
        .chain([ViewMode::thumbnails(MIN_THUMB_SIZE), ViewMode::Details])
    {
        pane.active_tab_mut().set_view(FolderView {
            mode,
            ..FolderView::default()
        });
        window.set_left_pane(models.view(&pane, true));
        let view = window.get_left_pane();
        assert_eq!(view.cursor, 2, "{mode:?}");
        for (name, selected) in [("docs", false), ("notes.txt", true), ("설계안.pdf", true)] {
            let items = labelled(&window, name, AccessibleRole::ListItem);
            assert_eq!(items.len(), 1, "{name} in {mode:?}");
            assert_eq!(
                items[0].accessible_item_selected(),
                Some(selected),
                "{name} in {mode:?}"
            );
        }
        // A tile has its kind and its size beside the icon; a folder no size.
        let shows = |text: &str| !labelled(&window, text, AccessibleRole::Text).is_empty();
        let tiles = mode == ViewMode::Tiles;
        assert_eq!(
            shows("1.2 MB"),
            tiles || mode == ViewMode::Details,
            "{mode:?}"
        );
        if tiles {
            let tile = labelled(&window, "설계안.pdf", AccessibleRole::ListItem).remove(0);
            let size = labelled(&window, "1.2 MB", AccessibleRole::Text).remove(0);
            let (at, room) = (tile.absolute_position(), tile.size());
            let (size_at, size_room) = (size.absolute_position(), size.size());
            assert!(
                size_at.x > at.x + 48.0 && size_at.y + size_room.height <= at.y + room.height,
                "{size_at:?} in {at:?} {room:?}"
            );
            assert_eq!(room.height, 60.0);
        }
    }
}

#[test]
fn the_grid_holds_as_many_items_a_row_as_rust_reckons() {
    let window = window();
    let models = PaneModels::default();
    let mut pane = listed_pane(
        (0..40)
            .map(|i| entry(&format!("p{i:02}.png"), EntryKind::File, 10))
            .collect(),
    );
    for (width, height) in [(1280.0, 800.0), (900.0, 560.0), (1900.0, 1000.0)] {
        window.window().set_size(LogicalSize::new(width, height));
        for mode in [
            ViewMode::Tiles,
            ViewMode::thumbnails(MIN_THUMB_SIZE),
            ViewMode::thumbnails(DEFAULT_THUMB_SIZE),
            ViewMode::thumbnails(MAX_THUMB_SIZE),
            ViewMode::MediumIcons,
            ViewMode::ExtraLargeIcons,
        ] {
            pane.active_tab_mut().set_view(FolderView {
                mode,
                ..FolderView::default()
            });
            window.set_left_pane(models.view(&pane, true));
            // The icons' list is as wide as the grid: the left pane's.
            let list = element_of(&window, "FileGrid::icons", false);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a pane is a few hundred pixels wide"
            )]
            let room = list.size().width.floor() as u32;
            let shape = grid_shape(mode, room, 40).expect("rows of items");
            assert_eq!(
                usize::try_from(window.get_line_items()).ok(),
                Some(shape.per_row),
                "{mode:?} in {room}"
            );
        }
    }
}

/// 휴지통 and 내 PC (NAV-16): a trash item called `name` of the temporary folder's trash, trashed
/// from its folder `from` of `size` bytes.
fn trashed(name: &str, from: &str, size: u64) -> rf_vfs::TrashItem {
    let base = std::env::temp_dir();
    let mut item = rf_vfs::TrashItem::at(base.join("Trash").join("files").join(name), false);
    item.original = Some(base.join(from).join(name));
    item.size = Some(size);
    item.deleted = Some(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1));
    item
}

/// A pane at the trash in its own view, which has listed `items`.
fn trash_pane(items: &[rf_vfs::TrashItem]) -> Pane {
    let trash = rf_vfs::ShellPlace::Trash.path();
    let (mut pane, request) = Pane::new(trash, VisibilityFilter::default());
    pane.active_tab_mut().set_view(FolderView::trash());
    pane.handle(LoadEvent::TrashItems {
        generation: request.generation,
        items: items.to_vec(),
    });
    pane.handle(LoadEvent::Listed {
        generation: request.generation,
        entries: items.iter().map(rf_vfs::trash_entry).collect(),
    });
    pane
}

#[test]
fn the_sidebar_lists_the_computer_before_the_drives_and_the_trash_after_them() {
    let window = window();
    let (disk, disk_label) = system_drive();
    let home = VPath::local(std::env::temp_dir()).expect("a local path");
    let [computer, trash] = rf_ui::places::shell_places();
    let places = vec![
        Place {
            label: "홈".to_owned(),
            path: home,
            kind: PlaceKind::Favorite(KnownFolder::Home),
            space: None,
            ejects: None,
        },
        computer,
        Place {
            label: disk_label.clone(),
            path: disk,
            kind: PlaceKind::Drive,
            space: None,
            ejects: None,
        },
        trash,
    ];
    let mut tree = Tree::new(VisibilityFilter::default());
    tree.set_roots(
        places
            .iter()
            .map(|place| (place.label.clone(), place.path.clone())),
    );
    let rows = Rc::new(TreeRows::default());
    rows.sync(&tree, &places);
    window.set_tree(ModelRc::from(Rc::clone(&rows)));
    // One head over 내 PC and the drives; none over 휴지통.
    assert_eq!(labelled(&window, "즐겨찾기", AccessibleRole::Text).len(), 1);
    assert_eq!(labelled(&window, "드라이브", AccessibleRole::Text).len(), 1);
    let mut drawn: Vec<(usize, String)> = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::ListItem)
        .find_all()
        .into_iter()
        .filter_map(|row| Some((row.accessible_item_index()?, row.accessible_label()?.into())))
        .collect();
    drawn.sort();
    assert_eq!(
        drawn,
        [
            (0, "홈".to_owned()),
            (1, "내 PC".to_owned()),
            (2, disk_label),
            (3, "휴지통".to_owned()),
        ]
    );
    // They are lists, not folders: no chevron, each with its own icon.
    for (label, icon) in [("내 PC", "computer"), ("휴지통", "delete")] {
        let row = &labelled(&window, label, AccessibleRole::ListItem)[0];
        assert_eq!(row.accessible_expandable(), Some(false), "{label}");
        let index = row.accessible_item_index().expect("a row");
        assert_eq!(
            rows.row_data(index).map(|row| row.icon.to_string()),
            Some(icon.to_owned())
        );
    }
    assert_eq!(
        rows.row_data(0).map(|row| row.icon.to_string()),
        Some("folder".to_owned())
    );
}

#[test]
fn the_trash_shows_its_own_columns_and_its_head_offers_them() {
    use slint::platform::PointerEventButton;
    let window = window();
    // Wide enough for every head of the trash to show in the left pane.
    window.window().set_size(LogicalSize::new(2400.0, 800.0));
    let pane = trash_pane(&[trashed("보고서.txt", "문서", 2048)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let toggled = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&toggled);
    window.on_column_toggled(move |side, column| record.borrow_mut().push((side, column)));
    // 이름, 원래 위치, 삭제한 날짜, 크기, by the name the item had.
    for head in ["이름", "원래 위치", "삭제한 날짜", "크기"] {
        assert!(
            !labelled(&window, head, AccessibleRole::Button).is_empty(),
            "the head {head}"
        );
    }
    assert!(!labelled(&window, "보고서.txt", AccessibleRole::ListItem).is_empty());
    let folder = std::env::temp_dir().join("문서").display().to_string();
    assert_eq!(labelled(&window, &folder, AccessibleRole::Text).len(), 1);
    // The head's menu offers the trash's columns, not a folder's.
    labelled(&window, "크기", AccessibleRole::Button)[0]
        .mock_single_click(PointerEventButton::Right);
    assert!(
        ElementHandle::find_by_accessible_label(&window, "수정한 날짜")
            .next()
            .is_none()
    );
    choose_item(&window, "삭제한 날짜");
    assert_eq!(toggled.borrow().as_slice(), [(0, 10)]);
}

#[test]
fn the_trash_s_questions_name_what_goes_and_start_on_cancel() {
    let window = window();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&answers);
    window.on_confirm_accepted(move || record.borrow_mut().push("accepted"));
    let record = Rc::clone(&answers);
    window.on_dialog_cancelled(move || record.borrow_mut().push("cancelled"));
    let items = vec![trashed("a.txt", "x", 1024), trashed("b.txt", "x", 1024)];
    let enter = char::from(Key::Return).to_string();
    for (confirm, button) in [
        (
            rf_ui::dialogs::Confirm::delete_from_trash(items.clone()),
            "영구 삭제",
        ),
        (
            rf_ui::dialogs::Confirm::empty_trash(items.clone()),
            "휴지통 비우기",
        ),
    ] {
        answers.borrow_mut().clear();
        window.set_dialog(DialogKind::None);
        window.set_confirm_view(ui_bridge::confirm_view(&confirm, 1));
        window.set_dialog(DialogKind::Confirm);
        slint::platform::update_timers_and_animations();
        assert_eq!(
            labelled(&window, &confirm.message, AccessibleRole::Text).len(),
            1,
            "{}",
            confirm.message
        );
        assert!(confirm.message.ends_with("되돌릴 수 없습니다."));
        assert!(confirm.message.contains("2개(2 KB)"));
        // Enter answers No: the keys start on 취소.
        chord(&window, &[&enter]);
        assert_eq!(answers.borrow().as_slice(), ["cancelled"], "{button}");
        // Only the button deletes.
        labelled(&window, button, AccessibleRole::Button)
            .last()
            .expect("the button")
            .invoke_accessible_default_action();
        assert_eq!(answers.borrow().as_slice(), ["cancelled", "accepted"]);
    }
}

#[test]
fn the_computer_shows_its_drives_as_tiles_with_their_bars() {
    let window = window();
    let (disk, disk_label) = system_drive();
    let places = vec![Place {
        label: disk_label.clone(),
        path: disk,
        kind: PlaceKind::Drive,
        space: Some(DiskSpace {
            total: 100 * 1024 * 1024 * 1024,
            free: 25 * 1024 * 1024 * 1024,
            available: 25 * 1024 * 1024 * 1024,
        }),
        ejects: None,
    }];
    let computer = rf_vfs::ShellPlace::Computer.path();
    let (mut pane, request) = Pane::new(computer.clone(), VisibilityFilter::default());
    pane.active_tab_mut().set_view(FolderView::computer());
    pane.handle(LoadEvent::Listed {
        generation: request.generation,
        entries: rf_ui::state::computer_entries(&places),
    });
    let models = PaneModels::default();
    models.set_drives(&computer, &places);
    let view = models.view(&pane, true);
    assert_eq!((view.mode, view.place), (7, 2));
    // Its tab has the icon of a computer.
    assert_eq!(view.tabs.row_data(0).map(|tab| tab.place), Some(2));
    let row = view.rows.row_data(0).expect("the drive's row");
    assert_eq!(row.name, disk_label.as_str());
    assert_eq!(row.size, "25 GB 남음 / 100 GB");
    assert!((row.fill - 0.75).abs() < 1e-6, "{}", row.fill);
    window.set_left_pane(view);
    assert!(!labelled(&window, &disk_label, AccessibleRole::ListItem).is_empty());
    assert_eq!(
        labelled(&window, "25 GB 남음 / 100 GB", AccessibleRole::Text).len(),
        1
    );
}

#[test]
fn the_trash_s_menus_offer_what_the_trash_allows_alone() {
    use slint::platform::PointerEventButton;
    let window = window();
    let pane = trash_pane(&[trashed("a.txt", "x", 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    let commands = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&commands);
    window.on_command(move |name| record.borrow_mut().push(name.to_string()));
    // The item's menu: 복원, 위치를 골라 꺼내기… and 영구 삭제…, nothing that writes or reads
    // (what the window shows of those names besides the menu stays as it was).
    let titles = [
        "복원",
        "위치를 골라 꺼내기…",
        "이동…",
        "복사…",
        "열기",
        "속성",
    ];
    let count = |title: &str| ElementHandle::find_by_accessible_label(&window, title).count();
    let before: Vec<usize> = titles.iter().map(|title| count(title)).collect();
    labelled(&window, "a.txt", AccessibleRole::ListItem)[0]
        .mock_single_click(PointerEventButton::Right);
    let after: Vec<usize> = titles.iter().map(|title| count(title)).collect();
    let came: Vec<&str> = titles
        .iter()
        .zip(before.iter().zip(&after))
        .filter(|(_, (before, after))| after > before)
        .map(|(title, _)| *title)
        .collect();
    assert_eq!(came, ["복원", "위치를 골라 꺼내기…"]);
    choose_item(&window, "위치를 골라 꺼내기…");
    assert_eq!(commands.borrow().as_slice(), ["restore-elsewhere"]);
    labelled(&window, "a.txt", AccessibleRole::ListItem)[0]
        .mock_single_click(PointerEventButton::Right);
    // (Its key, Delete, shows once the controller has set the shortcuts.)
    choose_item(&window, "영구 삭제…");
    assert_eq!(
        commands.borrow().as_slice(),
        ["restore-elsewhere", "delete-from-trash"]
    );
}

/// The strip above the trash's list (NAV-16): what the trash holds whatever a filter shows, and
/// its two buttons, each for the pane it is in and off while there is nothing for it. The list is
/// under it, a folder's has none, and neither has the page that says why the trash cannot be read.
#[test]
fn the_trash_has_a_strip_that_says_what_it_holds_and_empties_it() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::MacOs);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let record = calls.clone();
    window.on_pane_activated(move |side| record.note(format!("pane {side}")));
    let models = PaneModels::default();
    let button = |name: &str| labelled(&window, name, AccessibleRole::Button);
    let row_at = || labelled(&window, "b.txt", AccessibleRole::ListItem)[0].absolute_position();

    // A folder has none.
    window
        .set_right_pane(models.view(&listed_pane(vec![entry("b.txt", EntryKind::File, 1)]), true));
    let plain = row_at();
    assert!(button("휴지통 비우기…").is_empty() && button("모두 복원").is_empty());

    let mut unknown = trashed("c.txt", "x", 1024);
    unknown.original = None;
    let mut pane = trash_pane(&[
        trashed("a.txt", "x", 1024),
        trashed("b.txt", "x", 2048),
        unknown.clone(),
    ]);
    pane.active_tab_mut()
        .set_name_filter("b*", rf_search::PatternSyntax::Wildcard);
    window.set_right_pane(models.view(&pane, true));
    let strip = labelled(&window, "항목 3개 · 4 KB", AccessibleRole::Groupbox).remove(0);
    let (top, left, right, bottom) = edges(&strip);
    assert!((row_at().y - plain.y - strip.size().height).abs() < 0.5);
    let mut from = left;
    for name in ["모두 복원", "휴지통 비우기…"] {
        let button = button(name).remove(0);
        assert_eq!(button.accessible_enabled(), Some(true), "{name}");
        let (y, x, end, below) = edges(&button);
        assert!(
            y >= top && x >= from && end <= right && below <= bottom,
            "{name}"
        );
        from = end;
        click_at(&window, f32::midpoint(x, end), f32::midpoint(y, below));
    }
    assert_eq!(
        calls.take(),
        ["pane 1", "restore-all", "pane 1", "empty-trash"]
    );
    // The key of 휴지통 비우기… is told with it.
    assert_eq!(
        button("휴지통 비우기…")[0].accessible_description(),
        Some("⇧⌘⌫".into())
    );

    // Nothing goes back from a trash that knows no place, and an empty one has nothing to empty.
    for (items, note, on) in [
        (vec![unknown], "항목 1개 · 1 KB", [false, true]),
        (Vec::new(), "휴지통이 비어 있습니다", [false, false]),
    ] {
        window.set_right_pane(models.view(&trash_pane(&items), true));
        assert_eq!(labelled(&window, note, AccessibleRole::Groupbox).len(), 1);
        for (name, on) in ["모두 복원", "휴지통 비우기…"].into_iter().zip(on) {
            assert_eq!(button(name)[0].accessible_enabled(), Some(on), "{name}");
            button(name)[0].invoke_accessible_default_action();
        }
        let ran: &[&str] = if on[1] {
            &["pane 1", "empty-trash"]
        } else {
            &[]
        };
        assert_eq!(calls.take(), ran, "{note}");
    }

    // Before its first listing, and in the place of a list that did not come, there is none.
    let (mut pane, request) = Pane::new(
        rf_vfs::ShellPlace::Trash.path(),
        VisibilityFilter::default(),
    );
    window.set_right_pane(models.view(&pane, true));
    assert!(button("휴지통 비우기…").is_empty());
    pane.handle(LoadEvent::Failed {
        generation: request.generation,
        kind: rf_core::ErrorKind::PrivacyDenied,
    });
    window.set_right_pane(models.view(&pane, true));
    assert!(button("휴지통 비우기…").is_empty());
}

/// The strip of the trash fits every pane of the 900x560 window, the narrowest a pane gets (200px)
/// among them, at the usual look and at the largest, in Korean and in English: 휴지통 비우기… always
/// shows whole, the note beside it, and 모두 복원 only where all of it has room.
#[test]
fn the_strip_of_the_trash_fits_the_smallest_window_in_both_languages() {
    let (window, _models) = largest_list_menus();
    let mut item = trashed("a.txt", "x", 1_500_000_000);
    item.size = Some(1_500_000_000);
    let items: Vec<_> = (0..12)
        .map(|n| {
            let mut each = item.clone();
            each.name = format!("a{n}.txt").into();
            each
        })
        .collect();
    let models = PaneModels::default();
    let mut narrowest = f32::MAX;
    let mut whole = 0;
    for lang in [Lang::Ko, Lang::En] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        window.set_left_pane(models.view(&trash_pane(&items), true));
        let say = |key: &str| words.text(key, &[]);
        for (density, scale) in [(1, 100), (2, 130)] {
            window.set_density(density);
            window.set_font_scale(scale);
            for share in [0.1, 0.3, 0.5, 0.9] {
                window.set_split_share(share);
                slint::platform::update_timers_and_animations();
                let what = format!("{lang:?} {scale}% {share}");
                let pane = labelled(&window, &say("pane-left"), AccessibleRole::Groupbox);
                let (_, left, right, _) = edges(&pane[0]);
                narrowest = narrowest.min(right - left);
                let button = |key: &str| labelled(&window, &say(key), AccessibleRole::Button);
                let empty = button("command-empty-trash");
                assert_eq!(empty.len(), 1, "{what}");
                let (_, start, end, _) = edges(&empty[0]);
                assert!(end <= right, "{what}: {end} is past {right}");
                let note = element_of(&window, "TrashStrip::note-text", false);
                let (_, note_left, mut note_right, _) = edges(&note);
                assert!(
                    note_left >= left && note_right - note_left >= 40.0,
                    "{what}"
                );
                if let Some(restore) = button("command-restore-all").first() {
                    let (_, x, end, _) = edges(restore);
                    assert!(x >= note_right && end <= start, "{what}");
                    note_right = note_right.max(end);
                    whole += 1;
                }
                assert!(note_right <= start, "{what}: {note_right} is over {start}");
            }
        }
    }
    assert!((narrowest - 200.0).abs() < 1.0, "{narrowest}");
    // How many of them have room for it is up to the font.
    assert!(whole > 0, "모두 복원 shows in none of the panes");
}

#[test]
fn a_restore_s_conflict_shows_no_overwrite_at_all() {
    let window = window();
    let answers = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&answers);
    window.on_conflict_answered(move |choice, all| record.borrow_mut().push((choice, all)));
    window.set_conflict_view(ConflictView {
        can_overwrite: false,
        restore: true,
        incoming_label: "복원할 파일".into(),
        skip_hint: "이 파일은 휴지통에 그대로 둡니다".into(),
        ..conflict_view()
    });
    window.set_dialog(DialogKind::Conflict);
    // Skip, a numbered name and stopping the job: no overwrite, plain or by a condition.
    for overwrite in [
        "덮어쓰기",
        "더 새 파일만 덮어쓰기",
        "크기가 다를 때만 덮어쓰기",
    ] {
        assert_eq!(
            labelled(&window, overwrite, AccessibleRole::RadioButton).len(),
            0,
            "{overwrite}"
        );
    }
    assert_eq!(
        labelled(&window, "건너뛰기", AccessibleRole::RadioButton).len(),
        1
    );
    // ↑ goes no further than skipping, ↓ no further than the numbered name.
    let (up, down, enter) = (
        char::from(Key::UpArrow).to_string(),
        char::from(Key::DownArrow).to_string(),
        char::from(Key::Return).to_string(),
    );
    chord(&window, &[&up]);
    chord(&window, &[&up]);
    chord(&window, &[&enter]);
    chord(&window, &[&down]);
    chord(&window, &[&down]);
    chord(&window, &[&enter]);
    assert_eq!(answers.borrow().as_slice(), [(1, false), (2, false)]);
}

#[test]
fn a_place_of_the_shell_has_no_folders_button_in_its_path_row() {
    let window = window();
    let pane = trash_pane(&[trashed("a.txt", "x", 1)]);
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    assert!(!labelled(&window, "휴지통", AccessibleRole::Button).is_empty());
    assert_eq!(
        labelled(&window, "‘휴지통’ 하위 폴더", AccessibleRole::Button).len(),
        0
    );
    // A folder keeps its own.
    let pane = listed_pane(vec![entry("a.txt", EntryKind::File, 1)]);
    window.set_left_pane(models.view(&pane, true));
    assert_eq!(
        labelled(&window, "‘listed’ 하위 폴더", AccessibleRole::Button).len(),
        1
    );
}

/// The tokens of the light theme at `density` and `scale` (THEME-07), as a window shows them.
fn scaled_light(density: Density, scale: FontScale) -> theme::Tokens {
    theme::scaled(theme::Builtin::Light.tokens(), density, scale)
}

/// The looks the tests of THEME-07 go through: the normal one, the two ends, the one whose row
/// is its text's floor, and roomy rows of small text.
const LOOKS: [(Density, FontScale); 5] = [
    (Density::Normal, FontScale::Normal),
    (Density::Compact, FontScale::Smaller),
    (Density::Compact, FontScale::Largest),
    (Density::Roomy, FontScale::Largest),
    (Density::Roomy, FontScale::Smaller),
];

/// THEME-07: what Rust takes from the rows of 자세히 follows the theme's row height, not a fixed
/// 32 px: how many rows a page key moves (`page-rows`) and the row under a point (`spot-at`, which
/// a drop of another app, a long press and the wheel's zoom ask); the rows and the column heads
/// are that high, and the first row on screen follows a scroll by it.
#[test]
fn the_rows_on_screen_and_the_row_under_a_point_follow_the_row_height() {
    let window = window();
    let models = PaneModels::default();
    let pane = listed_pane(
        (0..80)
            .map(|i| entry(&format!("f{i:02}.txt"), EntryKind::File, 10))
            .collect(),
    );
    window.set_left_pane(models.view(&pane, true));
    for (density, scale) in LOOKS {
        let what = format!("{density:?} {scale:?}");
        let tokens = scaled_light(density, scale);
        let row = tokens.size.row_height;
        ui_bridge::show_theme(&window, &tokens);
        slint::platform::update_timers_and_animations();
        let first = labelled(&window, "f00.txt", AccessibleRole::ListItem).remove(0);
        let second = labelled(&window, "f01.txt", AccessibleRole::ListItem).remove(0);
        assert_eq!(first.size().height, row, "{what}: a row");
        let top = first.absolute_position().y;
        assert_eq!(
            second.absolute_position().y - top,
            row,
            "{what}: the next row"
        );
        let head = element_of(&window, "FileList::head", false);
        assert_eq!(head.size().height, row, "{what}: the column heads");
        let list = element_of(&window, "FileList::list", false);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a list is a few hundred pixels high"
        )]
        let fit = (list.size().height / row).floor() as i32;
        assert!(fit >= 5, "{what}: {fit}");
        assert_eq!(window.get_page_rows(), fit, "{what}: a page");
        // The row under a point: in the middle of a row, and on either side of its lower edge.
        let x = first.absolute_position().x + 60.0;
        for k in [0_i32, 1, 4, fit - 1] {
            #[expect(clippy::cast_precision_loss, reason = "a few rows")]
            let edge = top + row * (k + 1) as f32;
            for (y, index) in [(edge - row / 2.0, k), (edge - 1.0, k), (edge + 1.0, k + 1)] {
                let found = window.invoke_spot_at(x, y);
                assert!(found.found, "{what}: {y}");
                assert_eq!(found.index, index, "{what}: at {y}");
            }
        }
    }
}

/// THEME-07: the items of 목록 and the small icons are rows of the list (its row height less
/// 2px, and never less than their line of text and 6px; an item taking all but its gap), and the
/// names under the larger icons and the tiles' lines grow with the size of the text; at 보통 and
/// 100 % they are as before. Rust's reckoning of how many a row holds (its widths) stays the
/// screen's.
#[test]
fn the_items_of_the_icon_views_follow_the_row_height_and_the_size_of_the_text() {
    let window = window();
    let models = PaneModels::default();
    let mut pane = listed_pane(
        (0..12)
            .map(|i| entry(&format!("p{i:02}.png"), EntryKind::File, 10))
            .collect(),
    );
    let item =
        |window: &MainWindow| labelled(window, "p00.png", AccessibleRole::ListItem).remove(0);
    for (density, scale) in LOOKS {
        let what = format!("{density:?} {scale:?}");
        let tokens = scaled_light(density, scale);
        ui_bridge::show_theme(&window, &tokens);
        let row = tokens.size.row_height;
        // A small item's room: a row of the list less 2px, at least its line of text and 6px.
        let line = (row - 2.0).max(theme::line(tokens.font.body) + 6.0);
        let two_lines = 2.0 * theme::line(tokens.font.body);
        let grow = (two_lines - 42.0).max(0.0);
        let three_lines = theme::line(tokens.font.body) + 2.0 * theme::line(tokens.font.small);
        let tiles_grow = (three_lines - 57.0).max(0.0);
        for (mode, height) in [
            (ViewMode::List, line - 2.0),
            (ViewMode::SmallIcons, line - 4.0),
            (ViewMode::MediumIcons, 108.0 + grow),
            (ViewMode::LargeIcons, 152.0 + grow),
            (ViewMode::ExtraLargeIcons, 216.0 + grow),
            (ViewMode::thumbnails(DEFAULT_THUMB_SIZE), 248.0 + grow),
            (ViewMode::Tiles, 60.0 + tiles_grow),
        ] {
            pane.active_tab_mut().set_view(FolderView {
                mode,
                ..FolderView::default()
            });
            window.set_left_pane(models.view(&pane, true));
            slint::platform::update_timers_and_animations();
            assert_eq!(item(&window).size().height, height, "{what} {mode:?}");
            // No item is lower than its line of text and 2px.
            assert!(
                item(&window).size().height >= theme::line(tokens.font.body) + 2.0,
                "{what} {mode:?}"
            );
        }
    }
    // At 보통 and 100 % the heights are those before the tokens: 목록 30 − 2, 작은 아이콘 30 − 4,
    // 보통 아이콘 112 − 4, …
    ui_bridge::show_theme(&window, &scaled_light(Density::Normal, FontScale::Normal));
    pane.active_tab_mut().set_view(FolderView {
        mode: ViewMode::MediumIcons,
        ..FolderView::default()
    });
    window.set_left_pane(models.view(&pane, true));
    slint::platform::update_timers_and_animations();
    assert_eq!(item(&window).size().height, 108.0);
}

/// The plan's 900×560 rule at the largest look (THEME-07): at 넉넉하게 and 130 % the main
/// window's essential controls (the toolbar's buttons and field, both panes' tabs, path rows,
/// lists and status lines, the sidebar) lie inside the smallest window, and the lists keep room
/// for rows.
#[test]
fn the_main_window_s_controls_lie_inside_900_by_560_at_the_largest_look() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let models = PaneModels::default();
    let pane = listed_pane(
        (0..30)
            .map(|i| entry(&format!("f{i:02}.txt"), EntryKind::File, 10))
            .collect(),
    );
    window.set_left_pane(models.view(&pane, true));
    window.set_right_pane(models.view(&pane, false));
    for (density, scale) in [
        (Density::Roomy, FontScale::Largest),
        (Density::Compact, FontScale::Largest),
        (Density::Compact, FontScale::Smaller),
    ] {
        let what = format!("{density:?} {scale:?}");
        let tokens = scaled_light(density, scale);
        ui_bridge::show_theme(&window, &tokens);
        slint::platform::update_timers_and_animations();
        for label in ["뒤로", "앞으로", "위로"] {
            let button = labelled(&window, label, AccessibleRole::Button).remove(0);
            inside_the_smallest_window(&button, &format!("{what}: {label}"));
        }
        for label in [
            "새 폴더",
            "복사…",
            "이동…",
            "삭제",
            "이름 바꾸기",
            "되돌리기",
            "선택",
            "보기",
        ] {
            let buttons = labelled(&window, label, AccessibleRole::Button);
            assert!(!buttons.is_empty(), "{what}: {label}");
            for button in &buttons {
                inside_the_smallest_window(button, &format!("{what}: {label}"));
            }
        }
        let filter = labelled(&window, "이 폴더에서 거르기", AccessibleRole::TextInput).remove(0);
        inside_the_smallest_window(&filter, &format!("{what}: the filter"));
        let sidebar = ElementHandle::find_by_accessible_label(&window, "폴더 트리")
            .next()
            .expect("the sidebar");
        inside_the_smallest_window(&sidebar, &format!("{what}: the sidebar"));
        panes_keep_their_parts_in_the_smallest_window(&window, &tokens, &what);
    }
}

/// `element` lies inside a 900×560 window, and is not empty.
fn inside_the_smallest_window(element: &ElementHandle, what: &str) {
    let (at, size) = (element.absolute_position(), element.size());
    assert!(
        at.x >= 0.0
            && at.y >= 0.0
            && at.x + size.width <= 900.0
            && at.y + size.height <= 560.0
            && size.width > 0.0
            && size.height > 0.0,
        "{what} at {at:?} {size:?}"
    );
}

/// Both panes of a 900×560 window at `tokens` lie inside it with their tabs, column heads, a
/// list of at least five rows whose first row is in sight, and room for the status line.
fn panes_keep_their_parts_in_the_smallest_window(
    window: &MainWindow,
    tokens: &theme::Tokens,
    what: &str,
) {
    for side in ["왼쪽 패널", "오른쪽 패널"] {
        let (at, size) = shown_pane(window, side);
        assert!(
            at.x >= 0.0 && at.y >= 0.0 && at.x + size.width <= 900.0,
            "{what}: {side}"
        );
        assert!(
            at.y + size.height <= 560.0,
            "{what}: {side} {at:?} {size:?}"
        );
    }
    let tabs = labelled(window, "listed", AccessibleRole::Tab);
    assert_eq!(tabs.len(), 2, "{what}");
    for tab in &tabs {
        inside_the_smallest_window(tab, &format!("{what}: a tab"));
    }
    for right in [false, true] {
        let list = element_of(window, "FileList::list", right);
        inside_the_smallest_window(&list, &format!("{what}: a list"));
        assert!(
            list.size().height >= 5.0 * tokens.size.row_height,
            "{what}: a list {}px high",
            list.size().height
        );
        // The status line under the list.
        let bottom = list.absolute_position().y + list.size().height;
        assert!(
            bottom + 24.0 <= 560.0,
            "{what}: no room for the status line"
        );
        let head = element_of(window, "FileList::head", right);
        inside_the_smallest_window(&head, &format!("{what}: the column heads"));
    }
    // A row is as wide as its columns, which may reach past its pane (the list scrolls
    // sideways): its top and bottom, and its start, are inside.
    let rows = labelled(window, "f00.txt", AccessibleRole::ListItem);
    assert_eq!(rows.len(), 2, "{what}");
    for row in &rows {
        let (at, size) = (row.absolute_position(), row.size());
        assert!(
            at.x >= 0.0 && at.x + 100.0 <= 900.0 && at.y >= 0.0 && at.y + size.height <= 560.0,
            "{what}: the first row at {at:?} {size:?}"
        );
    }
}

/// THEME-07 at 900×560: where the conflict window's content is taller than the window may be, it
/// scrolls, its buttons stay at its foot inside the window, and the keys on the buttons bring the
/// end of the choices into sight above them. The overflow does not hang on the runner's fonts: at
/// 넉넉하게 and 130 % the description has eight lines (each at least the 18px of its text), which
/// with five 44px choices, the title and the cards puts the last choice below 600px on any font;
/// scrolled to the end, the last choice ends at most 560 − 104 (the bottom padding, the row of
/// buttons, the warning's least room and two gaps) and the title, 150px or more above, is out of
/// sight. At 보통 and 100 % with a short description the buttons are inside too.
#[test]
fn the_conflict_dialog_scrolls_under_its_buttons_at_the_largest_look() {
    let bottom = |element: &ElementHandle| element.absolute_position().y + element.size().height;
    let inside =
        |element: &ElementHandle| element.absolute_position().y >= 0.0 && bottom(element) <= 560.0;
    let long = (1..=8)
        .map(|line| format!("{line}번째 줄"))
        .collect::<Vec<_>>()
        .join("\n");
    // A window of its own for each look (the backend is set up once, by the first).
    let first = std::cell::Cell::new(true);
    let open = |density: Density, scale: FontScale, description: &str| {
        let window = if first.replace(false) {
            window()
        } else {
            let window = ui_bridge::new_main_window().expect("MainWindow builds");
            window.show().expect("the window shows");
            window
        };
        window.window().set_size(LogicalSize::new(900.0, 560.0));
        window.set_conflict_view(ConflictView {
            description: description.into(),
            ..conflict_view()
        });
        ui_bridge::show_theme(&window, &scaled_light(density, scale));
        window.set_dialog(DialogKind::Conflict);
        slint::platform::update_timers_and_animations();
        window
    };
    let normal = open(
        Density::Normal,
        FontScale::Normal,
        "‘a.txt’가 /home/me 에 있습니다.",
    );
    for label in ["작업 취소", "계속"] {
        let buttons = labelled(&normal, label, AccessibleRole::Button);
        assert_eq!(buttons.len(), 1, "{label}");
        assert!(inside(&buttons[0]), "{label}");
    }

    let window = open(Density::Roomy, FontScale::Largest, &long);
    for label in ["작업 취소", "계속"] {
        let buttons = labelled(&window, label, AccessibleRole::Button);
        assert!(
            buttons.iter().any(&inside),
            "{label}: {:?}",
            buttons
                .iter()
                .map(|button| (button.absolute_position(), button.size()))
                .collect::<Vec<_>>()
        );
    }
    // Where the last choice ends and starts; none while it is out of the dialog's sight.
    let last = || {
        labelled(
            &window,
            "크기가 다를 때만 덮어쓰기",
            AccessibleRole::RadioButton,
        )
        .first()
        .map(|row| (bottom(row), row.absolute_position().y))
    };
    // Where the title is; none once it is scrolled out of the dialog's sight.
    let title = || {
        labelled(
            &window,
            "같은 이름의 파일이 이미 있습니다",
            AccessibleRole::Text,
        )
        .first()
        .map(|text| text.absolute_position().y)
    };
    let foot = labelled(&window, "계속", AccessibleRole::Button)
        .into_iter()
        .find(|button| inside(button))
        .expect("the buttons at the foot");
    let foot_top = foot.absolute_position().y;
    assert!(
        last().is_none_or(|(end, _)| end > 560.0),
        "the content goes past the window: {:?}",
        last()
    );
    assert!(title().is_some_and(|y| y >= 0.0), "{:?}", title());
    // Tab puts the keys on the box, and the end of the content comes up above the buttons.
    press(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    assert!(
        last().is_some_and(|(end, start)| end <= foot_top && start >= 0.0),
        "{:?} below the buttons at {foot_top}",
        last()
    );
    assert!(
        title().is_none_or(|y| y < 0.0),
        "scrolled past the title: {:?}",
        title()
    );
    // Back on the choices (Tab past the buttons), the top shows again.
    for _ in 0..3 {
        press(&window, Key::Tab);
    }
    slint::platform::update_timers_and_animations();
    assert!(title().is_some_and(|y| y >= 0.0), "{:?}", title());
}

/// THEME-07 at 900×560: the picker's choice of what a name conflict does lies beside its heading
/// exactly where the two fit (heading + 12px + the track within the row), and under it where they
/// do not, so that its last choice stays inside the dialog whenever the track alone fits. The rule
/// is read from the widths the layout measured, since each runner draws the text in its own fonts
/// (a full-em Hangul font here makes 넉넉하게 + 130 % go under, a narrower one keeps it beside); a
/// look with 8px text and one with 60px text make sure both ways are taken on every font (30
/// Hangul syllables and six 24px paddings: at most 450px at 8px, at least 900px at 60px).
#[test]
fn the_picker_s_conflict_choice_goes_under_its_heading_where_it_does_not_fit_beside_it() {
    let sized = |body: f32| {
        let mut tokens = scaled_light(Density::Normal, FontScale::Normal);
        tokens.font.body = body;
        tokens
    };
    let first = std::cell::Cell::new(true);
    for (what, tokens, forced) in [
        (
            "normal 100",
            scaled_light(Density::Normal, FontScale::Normal),
            None,
        ),
        (
            "roomy 130",
            scaled_light(Density::Roomy, FontScale::Largest),
            None,
        ),
        (
            "compact 90",
            scaled_light(Density::Compact, FontScale::Smaller),
            None,
        ),
        ("8px text", sized(8.0), Some(true)),
        ("60px text", sized(60.0), Some(false)),
    ] {
        let window = if first.replace(false) {
            window()
        } else {
            let window = ui_bridge::new_main_window().expect("MainWindow builds");
            window.show().expect("the window shows");
            window
        };
        window.window().set_size(LogicalSize::new(900.0, 560.0));
        ui_bridge::show_theme(&window, &tokens);
        window.set_pick_view(pick_view());
        window.set_dialog(DialogKind::Pick);
        slint::platform::update_timers_and_animations();
        let width = |id: &str| {
            ElementHandle::find_by_element_id(&window, id)
                .next()
                .unwrap_or_else(|| panic!("{what}: {id}"))
                .size()
                .width
        };
        let (heading_w, track_w, room) = (
            width("PickDialog::policy-measure"),
            width("PickDialog::policy-track"),
            width("PickDialog::policy-box"),
        );
        let fits = heading_w + 12.0 + track_w <= room;
        if let Some(beside) = forced {
            assert_eq!(
                fits, beside,
                "{what}: {heading_w} + 12 + {track_w} of {room}"
            );
        }
        let heading = labelled(&window, "이름이 겹치면", AccessibleRole::Text).remove(0);
        let first_choice = labelled(&window, "물어보기", AccessibleRole::RadioButton).remove(0);
        let (h_at, h_size) = (heading.absolute_position(), heading.size());
        let c_at = first_choice.absolute_position();
        if fits {
            assert!(c_at.x > h_at.x + h_size.width, "{what}: beside");
            assert!(c_at.y < h_at.y + h_size.height, "{what}: on its line");
        } else {
            assert!(c_at.y >= h_at.y + h_size.height, "{what}: under it");
            assert!((c_at.x - h_at.x).abs() < 8.0, "{what}: under its start");
        }
        if track_w <= room {
            let last = labelled(
                &window,
                "크기가 다를 때만 덮어쓰기",
                AccessibleRole::RadioButton,
            )
            .remove(0);
            let dialog = ElementHandle::find_by_element_type_name(&window, "PickDialog")
                .next()
                .expect("the picker");
            let right = dialog.absolute_position().x + dialog.size().width;
            assert!(
                last.absolute_position().x + last.size().width <= right - 20.0,
                "{what}: the last choice ends at {} of {right}",
                last.absolute_position().x + last.size().width
            );
        }
    }
}

/// A conflict window at 900×560, 넉넉하게 and 130 %, whose description has `lines` lines: taller
/// than the window on any font (see `the_conflict_dialog_scrolls_under_its_buttons_at_the_largest_look`).
/// The first window of a test (the backend is set up once).
fn overflowing_conflict_window(lines: usize) -> MainWindow {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let description = (1..=lines)
        .map(|line| format!("{line}번째 줄"))
        .collect::<Vec<_>>()
        .join("\n");
    window.set_conflict_view(ConflictView {
        description: description.into(),
        ..conflict_view()
    });
    ui_bridge::show_theme(&window, &scaled_light(Density::Roomy, FontScale::Largest));
    window.set_dialog(DialogKind::Conflict);
    slint::platform::update_timers_and_animations();
    window
}

/// The five choices of the conflict window that are in sight, with their top and bottom.
fn choices_in_sight(window: &MainWindow) -> Vec<(String, ElementHandle, f32, f32)> {
    [
        "덮어쓰기",
        "건너뛰기",
        "이름 바꿔 둘 다 두기",
        "더 새 파일만 덮어쓰기",
        "크기가 다를 때만 덮어쓰기",
    ]
    .into_iter()
    .flat_map(|label| {
        labelled(window, label, AccessibleRole::RadioButton)
            .into_iter()
            .map(move |row| {
                let top = row.absolute_position().y;
                let bottom = top + row.size().height;
                (label.to_owned(), row, top, bottom)
            })
    })
    .collect()
}

/// Where the conflict window scrolls, its foot (the row of buttons pinned at the bottom) takes
/// every click: a click on its blank strip over a choice scrolled under it chooses nothing, where
/// a click on a choice in sight does. And a screen reader finds the box and each button once,
/// whether the window scrolls or not. With a four-line description the choices run from below
/// 390px (on fonts whose line is up to 1.45 times their size) to past 534px (at least 1×), so one
/// lies under the foot's strip at 488–500px on any font.
#[test]
fn the_conflict_window_s_foot_takes_its_clicks_and_holds_each_control_once() {
    let window = overflowing_conflict_window(4);
    let checked = |window: &MainWindow| {
        choices_in_sight(window)
            .into_iter()
            .filter(|(_, row, _, _)| row.accessible_checked() == Some(true))
            .map(|(label, ..)| label)
            .collect::<Vec<_>>()
    };
    for (label, role) in [
        ("남은 충돌에도 같은 선택 적용", AccessibleRole::Checkbox),
        ("작업 취소", AccessibleRole::Button),
        ("계속", AccessibleRole::Button),
    ] {
        assert_eq!(labelled(&window, label, role).len(), 1, "{label} once");
    }
    let foot = labelled(&window, "계속", AccessibleRole::Button).remove(0);
    let foot_top = foot.absolute_position().y;
    assert!(foot.absolute_position().y + foot.size().height <= 560.0);
    // The foot's blank strip: the 12px above its buttons.
    let under = (1_u8..=11)
        .map(|d| foot_top - f32::from(d))
        .find_map(|y| {
            choices_in_sight(&window)
                .into_iter()
                .find(|(_, _, top, bottom)| *top <= y && y < *bottom)
                .map(|(label, row, ..)| {
                    let x = row.absolute_position().x + row.size().width / 2.0;
                    (label, x, y)
                })
        })
        .expect("a choice under the foot's strip");
    assert_eq!(checked(&window), ["이름 바꿔 둘 다 두기"]);
    click_at(&window, under.1, under.2);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        checked(&window),
        ["이름 바꿔 둘 다 두기"],
        "a click on the foot over {}",
        under.0
    );
    // A choice in sight above the foot takes a click (the window scrolls, so the click goes
    // through its flicking first).
    let (label, row, _, _) = choices_in_sight(&window)
        .into_iter()
        .find(|(label, _, top, bottom)| {
            label == "건너뛰기" && *top >= 0.0 && *bottom <= foot_top - 12.0
        })
        .or_else(|| {
            choices_in_sight(&window)
                .into_iter()
                .find(|(label, _, top, bottom)| {
                    label != "이름 바꿔 둘 다 두기" && *top >= 0.0 && *bottom <= foot_top - 12.0
                })
        })
        .expect("a choice in sight");
    let at = row.absolute_position();
    click_at(&window, at.x + 40.0, at.y + row.size().height / 2.0);
    slint::platform::update_timers_and_animations();
    assert_eq!(checked(&window), [label]);
    // Scrolled to the end (the keys on the box), where the content's own room for the buttons
    // lies under the foot: still one of each.
    press(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    for (label, role) in [
        ("남은 충돌에도 같은 선택 적용", AccessibleRole::Checkbox),
        ("작업 취소", AccessibleRole::Button),
        ("계속", AccessibleRole::Button),
    ] {
        assert_eq!(
            labelled(&window, label, role).len(),
            1,
            "{label} once, at the end"
        );
    }
}

/// Where the conflict window scrolls, ↑ and ↓ bring the chosen choice and the warning under the
/// choices into sight above the buttons; a new question starts at the top again.
#[test]
fn the_conflict_window_brings_the_chosen_choice_and_its_warning_into_sight() {
    let window = overflowing_conflict_window(8);
    let foot_top = labelled(&window, "계속", AccessibleRole::Button)
        .remove(0)
        .absolute_position()
        .y;
    let title = |window: &MainWindow| {
        labelled(
            window,
            "같은 이름의 파일이 이미 있습니다",
            AccessibleRole::Text,
        )
        .first()
        .map(|text| text.absolute_position().y)
    };
    assert!(title(&window).is_some_and(|y| y >= 0.0));
    // ↓ twice: 크기가 다를 때만 덮어쓰기, which overwrites this file, and says so.
    press(&window, Key::DownArrow);
    press(&window, Key::DownArrow);
    slint::platform::update_timers_and_animations();
    let chosen = choices_in_sight(&window)
        .into_iter()
        .find(|(label, ..)| label == "크기가 다를 때만 덮어쓰기")
        .expect("the chosen choice in sight");
    assert_eq!(chosen.1.accessible_checked(), Some(true));
    assert!(
        chosen.2 >= 0.0 && chosen.3 <= foot_top,
        "{} to {}",
        chosen.2,
        chosen.3
    );
    let warning = labelled(
        &window,
        "있던 파일의 내용은 되살릴 수 없습니다.",
        AccessibleRole::Text,
    )
    .remove(0);
    let warning_end = warning.absolute_position().y + warning.size().height;
    assert!(
        warning_end <= foot_top,
        "the warning ends at {warning_end}, the foot at {foot_top}"
    );
    assert!(
        title(&window).is_none_or(|y| y < 0.0),
        "scrolled down: {:?}",
        title(&window)
    );
    // A new question: the top again, its title in sight.
    window.set_conflict_view(ConflictView {
        serial: 2,
        description: "a\nb\nc\nd\ne\nf\ng\nh".into(),
        ..conflict_view()
    });
    slint::platform::update_timers_and_animations();
    assert!(
        title(&window).is_some_and(|y| y >= 0.0),
        "{:?}",
        title(&window)
    );
}

/// The window of unfinished jobs stays inside the window's room (THEME-07): with eight jobs and
/// a long note at 넉넉하게 and 130 % in 900×560 its list gives up rows (and scrolls) so that the
/// dialog, its 닫기 included, keeps 12px from the window's edges; at 보통 and 100 % in the usual
/// window the list shows five jobs and a half, as before. The note has six lines, so the dialog
/// would pass 560px on any font without the cap (six lines of at least 18px, a 26px title, a
/// 320px list, 닫기 and the paddings).
#[test]
fn the_window_of_unfinished_jobs_stays_inside_the_window() {
    let window = window();
    let rows: Vec<SharedString> = (1..=8)
        .map(|i| SharedString::from(format!("새로 만들기 · 새 폴더 {i} → /home/me")))
        .collect();
    window.set_recovery_view(RecoveryView {
        serial: 1,
        title: "지난번에 끝나지 않은 작업이 8개 있습니다".into(),
        note: "하나\n둘\n셋\n넷\n다섯\n여섯".into(),
        rows: ModelRc::new(slint::VecModel::from(rows)),
    });
    window.set_dialog(DialogKind::Recovery);
    slint::platform::update_timers_and_animations();
    let dialog = || {
        ElementHandle::find_by_element_type_name(&window, "RecoveryDialog")
            .next()
            .expect("the dialog")
    };
    let list = || element_of(&window, "RecoveryDialog::jobs", false);
    assert_eq!(list().size().height, 320.0, "five jobs and a half");
    ui_bridge::show_theme(&window, &scaled_light(Density::Roomy, FontScale::Largest));
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    slint::platform::update_timers_and_animations();
    let (at, size) = (dialog().absolute_position(), dialog().size());
    assert!(
        at.y >= 12.0 - 0.5 && at.y + size.height <= 548.0 + 0.5,
        "the dialog at {at:?} {size:?}"
    );
    assert!(list().size().height >= 56.0, "a job in sight at least");
    let close = labelled(&window, "닫기", AccessibleRole::Button).remove(0);
    let end = close.absolute_position().y + close.size().height;
    assert!(end <= 548.0, "닫기 ends at {end}");
}

/// The screens cap the job panel under the panes as Rust does (`Theme.job-panel-height`,
/// `theme::job_panel_height`), with its floor.
#[test]
fn the_screens_cap_the_job_panel_as_rust_does() {
    let window = window();
    let shown = window.global::<Theme<'_>>();
    for (height, wanted, row, chrome, floor) in [
        (560.0, 120.0, 32.0, 230.0, 105.0),
        (560.0, 900.0, 40.0, 260.0, 123.0),
        (560.0, 900.0, 32.0, 230.0, 105.0),
        (560.0, 900.0, 32.0, 470.0, 105.0),
        (560.0, 80.0, 32.0, 470.0, 105.0),
        (300.0, 400.0, 40.0, 280.0, 0.0),
        (800.0, 0.0, 32.0, 230.0, 105.0),
    ] {
        assert_eq!(
            shown.invoke_job_panel_height(height, wanted, row, chrome, floor),
            theme::job_panel_height(height, wanted, row, chrome, floor),
            "{height} {wanted} {row} {chrome} {floor}"
        );
    }
}

/// Both panes at a folder of forty files, listed with the default columns (크기, 수정한 날짜,
/// 종류) as the app lists a folder: two panes side by side at 900px are narrower than those
/// columns, and show their sideways bar under the rows.
fn panes_with_default_columns(window: &MainWindow) {
    let pane = listed_pane(
        (0..40)
            .map(|n| entry(&format!("f{n}.txt"), EntryKind::File, 10))
            .collect(),
    );
    let models = PaneModels::default();
    window.set_left_pane(models.view(&pane, true));
    window.set_right_pane(models.view(&pane, false));
}

/// The columns of both panes are wider than their lists: the sideways bars show. A head that
/// reaches past its list's right edge (the heads are found while some of them shows: those
/// wholly past the pane's edge are not).
fn sideways_bars_show(window: &MainWindow) -> bool {
    let heads: Vec<ElementHandle> = ["크기", "수정한 날짜", "종류"]
        .iter()
        .flat_map(|title| labelled(window, title, AccessibleRole::Button))
        .collect();
    let lists = labelled(window, "항목 목록", AccessibleRole::List);
    lists.len() == 2
        && lists.iter().all(|list| {
            let (at, size) = (list.absolute_position(), list.size());
            heads.iter().any(|head| {
                let (head_at, head_size) = (head.absolute_position(), head.size());
                (head_at.y + head_size.height - at.y).abs() < 1.0
                    && head_at.x >= at.x
                    && head_at.x < at.x + size.width
                    && head_at.x + head_size.width > at.x + size.width
            })
        })
}

/// Shows `window` at the density and the size of text of the settings' numbers (`density`,
/// `percent`), as the controller does (`ui_bridge::follow_theme`, which the window was given),
/// and checks that it shows them.
fn show_look(window: &MainWindow, density: i32, percent: i32) {
    window.set_density(density);
    window.set_font_scale(percent);
    slint::platform::update_timers_and_animations();
    let look = (
        [Density::Compact, Density::Normal, Density::Roomy]
            [usize::try_from(density).expect("0 to 2")],
        FontScale::of_percent(i64::from(percent)).expect("a size of text"),
    );
    assert_eq!(
        ui_bridge::shown_theme(window),
        theme::scaled(tokens_of(0), look.0, look.1),
        "{look:?}"
    );
}

/// The job panel under the panes with more than a small window gives it: a job running, one
/// waiting, 최근 완료 open with two lines, and 되돌리기 기록 open with two records.
fn fill_job_panel(window: &MainWindow) {
    window.set_job_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        JobRowView {
            current: "a.bin".into(),
            graphed: true,
            ..job_row("복사 중")
        },
    ]))));
    window.set_job_queue(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        waiting_row("복사 · b → 백업", false, false),
    ]))));
    window.set_recent_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        RecentRowView {
            stats: "복사 12개 · 걸린 시간 1초".into(),
            ..recent_row("복사했습니다", false)
        },
        RecentRowView {
            stats: "이동 3개 · 걸린 시간 2초".into(),
            ..recent_row("이동했습니다", false)
        },
    ]))));
    window.set_recent_title(rf_ui::words::recent_head(2).into());
    window.set_recent_open(true);
    window.set_history_title("되돌리기 기록 2개".into());
    window.set_history_open(true);
    window.set_history_heads(1);
    window.set_history_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        history_head("되돌릴 수 있음 2개", 0),
        history_row("이름 바꾸기: a.txt → b.txt", "처음", 0, 0, 1),
        history_row("새 폴더: c", "마지막", 1, 1, 1),
    ]))));
}

/// The lines of `fill_job_panel` in the order of the keys (`panel-line`): each by a text at its
/// top and one at its foot, and the list of the panel it is in (empty for none).
fn filled_job_panel_lines() -> Vec<(String, String, &'static str)> {
    let recent = rf_ui::words::recent_head(2);
    vec![
        ("복사 중".into(), "a.bin".into(), ""),
        (
            "복사 · b → 백업".into(),
            "복사 · b → 백업".into(),
            "대기 중인 작업",
        ),
        (recent.clone(), recent, ""),
        (
            "복사했습니다".into(),
            "복사 12개 · 걸린 시간 1초".into(),
            "최근 완료",
        ),
        (
            "이동했습니다".into(),
            "이동 3개 · 걸린 시간 2초".into(),
            "최근 완료",
        ),
        ("되돌리기 기록 2개".into(), "되돌리기 기록 2개".into(), ""),
        (
            "이름 바꾸기: a.txt → b.txt".into(),
            "처음".into(),
            "되돌리기 기록",
        ),
        ("새 폴더: c".into(), "마지막".into(), "되돌리기 기록"),
    ]
}

/// The part of the main window the job panel under the panes shows in: from `gap-m` under the
/// lowest pane to the foot of the window, `height` tall.
fn docked_panel_view(window: &MainWindow, height: f32) -> (f32, f32) {
    let gap = ui_bridge::shown_theme(window).size.gap_m;
    let panes_end = ["왼쪽 패널", "오른쪽 패널"]
        .iter()
        .map(|label| {
            let pane = labelled(window, label, AccessibleRole::Groupbox).remove(0);
            pane.absolute_position().y + pane.size().height
        })
        .fold(0.0_f32, f32::max);
    (panes_end + gap, height)
}

/// The texts `top` and `foot` of a line of the panel show whole between `from` and `to`, and
/// within the view of the panel's list labelled `list` (none for an empty one). (The testing
/// backend finds only what shows at least in part.)
fn panel_line_shows(
    window: &MainWindow,
    (top, foot, list): &(String, String, &'static str),
    (from, to): (f32, f32),
) -> bool {
    let (mut from, mut to) = (from, to);
    if !list.is_empty() {
        // A list the window does not show at all is not found.
        let Some(list) = labelled(window, list, AccessibleRole::List).pop() else {
            return false;
        };
        from = from.max(list.absolute_position().y);
        to = to.min(list.absolute_position().y + list.size().height);
    }
    let whole = |element: &ElementHandle| {
        let (at, size) = (element.absolute_position(), element.size());
        size.height > 0.0 && at.y >= from && at.y + size.height <= to
    };
    [top, foot].iter().all(|text| {
        labelled(window, text, AccessibleRole::Text)
            .iter()
            .any(whole)
    })
}

/// The keys go into the job panel under the panes (F6) on line `line`: it shows whole, from the
/// first line to the last and back.
fn keys_show_each_panel_line(window: &MainWindow, view: (f32, f32), what: &str) {
    let lines = filled_job_panel_lines();
    let order: Vec<usize> = (0..lines.len()).chain((0..lines.len()).rev()).collect();
    window.set_panel_button(0);
    window.invoke_focus_panel();
    for line in order {
        window.set_panel_line(i32::try_from(line).expect("a line"));
        slint::platform::update_timers_and_animations();
        assert!(
            panel_line_shows(window, &lines[line], view),
            "{what}: the keys' line {line} shows"
        );
    }
    window.invoke_focus_panes();
    slint::platform::update_timers_and_animations();
}

/// The wheel over the job panel under the panes reaches its last line: the last record of
/// 되돌리기 기록 and its 되돌리기, the lowest of the panel's two. A turn of the wheel (eight
/// steps 50ms apart) at the panel's top scrolls the panel to its end; after a pause, a turn at
/// its foot scrolls the list there to its end (Slint's lists leave the wheel to the one that
/// scrolled last for a while).
fn wheel_reaches_the_panel_s_last_line(window: &MainWindow, view: (f32, f32), what: &str) {
    assert!(view.1 - view.0 > 8.0, "{what}");
    for y in [view.0 + 4.0, view.1 - 4.0] {
        for _ in 0..8 {
            window
                .window()
                .dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(300.0, y),
                    delta_x: 0.0,
                    delta_y: -120.0,
                });
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        }
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1000));
    }
    let last = filled_job_panel_lines().pop().expect("a last line");
    let button = labelled(window, "되돌리기", AccessibleRole::Button)
        .into_iter()
        .max_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
        .expect("the records' buttons");
    let (at, size) = (button.absolute_position(), button.size());
    assert!(
        panel_line_shows(window, &last, view) && at.y >= view.0 && at.y + size.height <= view.1,
        "{what}: the wheel reaches the panel's last line and button"
    );
    // Back to the top, as the keys' first line takes it.
    window.set_panel_line(0);
    window.invoke_focus_panel();
    slint::platform::update_timers_and_animations();
    window.invoke_focus_panes();
    slint::platform::update_timers_and_animations();
}

/// The job panel under the panes leaves each pane three rows of its list (LAY-09): at 900×560,
/// side by side, in 자세히 with the default columns (wider than a pane there: its sideways bar
/// shows under the rows and counts), at 보통 + 100 % and 넉넉하게 + 130 %, with a job running,
/// one waiting, and 최근 완료 and 되돌리기 기록 open. What it does not hold scrolls inside it: the
/// wheel reaches its last line, and the keys show each line they go to. (The rows are measured
/// against the shown theme's row height, not a fixed number.)
#[test]
fn the_docked_job_panel_leaves_each_pane_three_rows_and_scrolls_the_rest() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    for (density, percent) in [(1, 100), (2, 130)] {
        show_look(&window, density, percent);
        let what = format!("density {density}, {percent} %");
        assert!(
            sideways_bars_show(&window),
            "{what}: the columns are wider than the panes"
        );
        let row = ui_bridge::shown_theme(&window).size.row_height;
        let lists = labelled(&window, "항목 목록", AccessibleRole::List);
        assert_eq!(lists.len(), 2, "{what}");
        for list in &lists {
            let height = list.size().height;
            assert!(
                height >= 3.0 * row,
                "{what}: a pane's list is {height}px, rows of {row}px"
            );
        }
        let view = docked_panel_view(&window, 560.0);
        let panel = labelled(&window, "작업", AccessibleRole::Groupbox).remove(0);
        assert!(
            (panel.absolute_position().y - view.0).abs() < 0.01,
            "{what}"
        );
        assert!(
            !panel_line_shows(&window, &filled_job_panel_lines()[7], view),
            "{what}: the panel is cut to its height"
        );
        wheel_reaches_the_panel_s_last_line(&window, view, &what);
        keys_show_each_panel_line(&window, view, &what);
    }
}

/// The three rows of each pane over the job panel (LAY-09) are there under the strip of the trash
/// too: the strip counts among the pane's fixed rows (`Pane.chrome`).
#[test]
fn the_docked_job_panel_leaves_the_trash_three_rows_under_its_strip() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let items = ["a.txt", "b.txt", "c.txt", "d.txt"].map(|name| trashed(name, "x", 1));
    let models = PaneModels::default();
    window.set_right_pane(models.view(&trash_pane(&items), false));
    fill_job_panel(&window);
    for (density, percent) in [(1, 100), (2, 130)] {
        show_look(&window, density, percent);
        let strip = element_of(&window, "TrashStrip::note-text", false);
        assert!(strip.size().height > 0.0);
        let row = ui_bridge::shown_theme(&window).size.row_height;
        for list in labelled(&window, "항목 목록", AccessibleRole::List) {
            let height = list.size().height;
            assert!(
                height >= 3.0 * row,
                "{percent} %: a pane's list is {height}px, rows of {row}px"
            );
        }
    }
}

/// One pane above the other, the job panel under them never shows less than a running job's
/// row (LAY-09, its floor): at the least window, 900×560, where the panes cannot keep three
/// rows each, the floor wins over them; at 900×900 both fit. At 보통 + 100 % and 넉넉하게 +
/// 130 % alike, the panes and the panel do not overlap, the job's row shows whole, the wheel
/// reaches the panel's last line, and the keys (F6) show each line they go to.
#[test]
fn the_stacked_job_panel_keeps_its_floor_and_shows_the_keys_line() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.set_stacked(true);
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    for height in [560.0, 900.0] {
        window.window().set_size(LogicalSize::new(900.0, height));
        for (density, percent) in [(1, 100), (2, 130)] {
            show_look(&window, density, percent);
            let what = format!("{height}px, density {density}, {percent} %");
            let view = docked_panel_view(&window, height);
            let panel = labelled(&window, "작업", AccessibleRole::Groupbox).remove(0);
            assert!(
                (panel.absolute_position().y - view.0).abs() < 0.01,
                "{what}"
            );
            let (upper, lower) = (
                labelled(&window, "왼쪽 패널", AccessibleRole::Groupbox).remove(0),
                labelled(&window, "오른쪽 패널", AccessibleRole::Groupbox).remove(0),
            );
            assert!(
                upper.absolute_position().y + upper.size().height <= lower.absolute_position().y,
                "{what}: the panes overlap"
            );
            assert!(view.0 < view.1, "{what}");
            // The floor: the running job's row, from its title to its file and its buttons.
            assert!(
                panel_line_shows(&window, &filled_job_panel_lines()[0], view),
                "{what}: the running job's row shows whole"
            );
            let cancel = labelled(&window, "취소", AccessibleRole::Button)
                .into_iter()
                .min_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y))
                .expect("a 취소");
            assert!(
                cancel.absolute_position().y + cancel.size().height <= view.1,
                "{what}"
            );
            let row = ui_bridge::shown_theme(&window).size.row_height;
            if height >= 900.0 {
                for list in labelled(&window, "항목 목록", AccessibleRole::List) {
                    let list_height = list.size().height;
                    assert!(
                        list_height >= 3.0 * row,
                        "{what}: a pane's list is {list_height}px, rows of {row}px"
                    );
                }
            }
            assert!(
                !panel_line_shows(&window, &filled_job_panel_lines()[7], view),
                "{what}: the panel is cut to its height"
            );
            wheel_reaches_the_panel_s_last_line(&window, view, &what);
            keys_show_each_panel_line(&window, view, &what);
        }
    }
}

/// One pane above the other with the divider off the middle, the smaller pane keeps its three
/// rows above the job panel (LAY-09) where the window can give them: shares 0.6 and 0.4, at
/// 1280×800 at 보통 + 100 % and 1280×1000 at 넉넉하게 + 130 %, the panel wanting more than it
/// gets.
#[test]
fn the_smaller_of_two_stacked_panes_keeps_its_three_rows() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.set_stacked(true);
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    for (density, percent, height) in [(1, 100, 800.0), (2, 130, 1000.0)] {
        window.window().set_size(LogicalSize::new(1280.0, height));
        show_look(&window, density, percent);
        for share in [0.6, 0.4] {
            window.set_split_share(share);
            slint::platform::update_timers_and_animations();
            let what = format!("density {density}, {percent} %, share {share}");
            let row = ui_bridge::shown_theme(&window).size.row_height;
            let lists = labelled(&window, "항목 목록", AccessibleRole::List);
            assert_eq!(lists.len(), 2, "{what}");
            // The smaller pane's list is three rows exactly there, within the rounding of the
            // shares (0.6 is no exact float).
            for list in &lists {
                let list_height = list.size().height;
                assert!(
                    list_height >= 3.0 * row - 0.01,
                    "{what}: a pane's list is {list_height}px, rows of {row}px"
                );
            }
            let view = docked_panel_view(&window, height);
            assert!(
                !panel_line_shows(&window, &filled_job_panel_lines()[7], view),
                "{what}: the panel is cut to its height"
            );
        }
    }
}

/// A list of the job panel under the panes taller than the room the panel has shows the keys'
/// line, not the list's top (LAY-09): 900×700, one pane above the other, 보통 + 100 %, 되돌리기
/// 기록 open with three records (its list holds them all, as 최근 완료 is empty) in a panel cut
/// below that list's height; the keys on the third record show it whole.
#[test]
fn a_list_of_the_docked_panel_taller_than_its_room_shows_the_keys_line() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 700.0));
    window.set_stacked(true);
    panes_with_default_columns(&window);
    show_look(&window, 1, 100);
    window.set_history_title("되돌리기 기록 3개".into());
    window.set_history_open(true);
    window.set_history_heads(1);
    window.set_history_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        history_head("되돌릴 수 있음 3개", 0),
        history_row("이름 바꾸기: a.txt → b.txt", "처음", 0, 0, 1),
        history_row("새 폴더: c", "둘째", 1, 1, 1),
        history_row("새 폴더: d", "마지막", 2, 2, 1),
    ]))));
    slint::platform::update_timers_and_animations();
    let view = docked_panel_view(&window, 700.0);
    let list = labelled(&window, "되돌리기 기록", AccessibleRole::List).remove(0);
    assert!(
        list.size().height > view.1 - view.0,
        "the list ({}px) is taller than the panel's room ({}px)",
        list.size().height,
        view.1 - view.0
    );
    let third = (
        "새 폴더: d".to_owned(),
        "마지막".to_owned(),
        "되돌리기 기록",
    );
    assert!(!panel_line_shows(&window, &third, view));
    // The keys: the head is line 0, the records 1 to 3.
    window.set_panel_button(0);
    window.set_panel_line(3);
    window.invoke_focus_panel();
    slint::platform::update_timers_and_animations();
    assert!(
        panel_line_shows(&window, &third, view),
        "the keys' line shows"
    );
    let first = (
        "이름 바꾸기: a.txt → b.txt".to_owned(),
        "처음".to_owned(),
        "되돌리기 기록",
    );
    window.set_panel_line(1);
    slint::platform::update_timers_and_animations();
    assert!(
        panel_line_shows(&window, &first, view),
        "the keys' line shows"
    );
}

/// The keys of the floating job window show the one line they are on (LAY-09), not the block of
/// the running jobs: with eight jobs running in a window of 460px at 넉넉하게 + 130 %, each line the
/// keys go down to lies within the window, the last one too (measured).
#[test]
fn the_job_window_s_keys_show_their_line_among_many_running_jobs() {
    i_slint_backend_testing::init_no_event_loop();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    ui_bridge::follow_theme(&own);
    own.window().set_size(LogicalSize::new(520.0, 460.0));
    own.set_density(2);
    own.set_font_scale(130);
    slint::platform::update_timers_and_animations();
    assert_eq!(
        ui_bridge::shown_theme(&own),
        theme::scaled(tokens_of(0), Density::Roomy, FontScale::Largest)
    );
    let running: Vec<JobRowView> = (1..=8)
        .map(|n| JobRowView {
            current: format!("f{n}.bin").into(),
            ..job_row(&format!("복사 중 {n}"))
        })
        .collect();
    own.set_job_rows(ModelRc::from(Rc::new(slint::VecModel::from(running))));
    own.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    let in_view = |element: &ElementHandle| {
        let (at, size) = (element.absolute_position(), element.size());
        at.y >= 0.0 && at.y + size.height <= 460.0
    };
    // The line of job `n` shows whole: its name, at its top, and its file, at its foot.
    let line_shows = |n: usize| {
        let name = labelled_in(&own, &format!("복사 중 {n}"), AccessibleRole::Text);
        let file = labelled_in(&own, &format!("f{n}.bin"), AccessibleRole::Text);
        name.iter().any(in_view) && file.iter().any(in_view)
    };
    let panel = labelled_in(&own, "작업", AccessibleRole::Groupbox).remove(0);
    assert!(
        panel.size().height > 460.0,
        "the rows are taller than the window"
    );
    assert!(!line_shows(8));
    // ↓ from the first line to the last, one line at a time, as the panel's keys move.
    for line in 0..8 {
        own.set_panel_line(line);
        own.set_panel_button(0);
        slint::platform::update_timers_and_animations();
        let n = usize::try_from(line).expect("a line") + 1;
        assert!(line_shows(n), "the keys' line {n} shows");
    }
    assert!(!line_shows(1), "the window scrolled to the last line");
}

/// The keys' line in the job panel is a place among its lines (Rust's index): when the lines
/// above it change, the line the keys are on moves, or another takes its place, and the panel
/// shows it again (LAY-09). 900×560, one pane above the other, 보통 + 100 %: the keys go down to
/// the last record of 되돌리기 기록 and back up to its head, which then sits at the top of the
/// panel; the running job ends, the waiting one starts and 최근 완료 gains a line, so the head
/// moves up by the waiting row; then the ended job's record comes first in 되돌리기 기록. Each
/// time the keys' line shows whole (measured).
#[test]
fn the_keys_line_stays_in_sight_as_the_job_panel_s_lines_change() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_stacked(true);
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    show_look(&window, 1, 100);
    let view = docked_panel_view(&window, 560.0);
    window.set_panel_button(0);
    window.invoke_focus_panel();
    for line in [0, 1, 2, 3, 4, 5, 6, 7, 6, 5] {
        window.set_panel_line(line);
        slint::platform::update_timers_and_animations();
    }
    let head = (
        "되돌리기 기록 2개".to_owned(),
        "되돌리기 기록 2개".to_owned(),
        "",
    );
    assert!(panel_line_shows(&window, &head, view));

    // The running job ends; the one that waited runs; 최근 완료 lists the ended one first.
    window.set_job_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        JobRowView {
            current: "b.bin".into(),
            graphed: true,
            ..job_row("이동 중")
        },
    ]))));
    window.set_job_queue(ModelRc::from(Rc::new(
        slint::VecModel::<JobRowView>::default(),
    )));
    window.set_recent_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        RecentRowView {
            stats: "복사 1개 · 걸린 시간 3초".into(),
            ..recent_row("복사했습니다", false)
        },
        RecentRowView {
            stats: "복사 12개 · 걸린 시간 1초".into(),
            ..recent_row("복사했습니다", false)
        },
        RecentRowView {
            stats: "이동 3개 · 걸린 시간 2초".into(),
            ..recent_row("이동했습니다", false)
        },
    ]))));
    window.set_recent_title(rf_ui::words::recent_head(3).into());
    slint::platform::update_timers_and_animations();
    // Line 5 is still the head of 되돌리기 기록 (the head of 최근 완료 is line 1, its lines 2 to
    // 4), 44px higher than it was.
    assert!(
        panel_line_shows(&window, &head, view),
        "the keys' line shows after the lines above it changed"
    );

    // The keys on the first record.
    window.set_panel_line(6);
    slint::platform::update_timers_and_animations();
    let first_record = (
        "이름 바꾸기: a.txt → b.txt".to_owned(),
        "처음".to_owned(),
        "되돌리기 기록",
    );
    assert!(panel_line_shows(&window, &first_record, view));
    // The ended job's record comes first: line 6 is now that record.
    window.set_history_title("되돌리기 기록 3개".into());
    window.set_history_rows(ModelRc::from(Rc::new(slint::VecModel::from(vec![
        history_head("되돌릴 수 있음 3개", 0),
        history_row("복사: a.bin → 백업", "새것", 0, 0, 1),
        history_row("이름 바꾸기: a.txt → b.txt", "처음", 1, 1, 1),
        history_row("새 폴더: c", "마지막", 2, 2, 1),
    ]))));
    slint::platform::update_timers_and_animations();
    let newest = (
        "복사: a.bin → 백업".to_owned(),
        "새것".to_owned(),
        "되돌리기 기록",
    );
    assert!(
        panel_line_shows(&window, &newest, view),
        "the record that took the keys' line shows"
    );
}

/// One pane above the other, the job panel's cap follows the divider while it is dragged, not
/// only once it is let go (LAY-09): 1280×800, 보통 + 100 %, the panel wanting more than it gets,
/// the divider dragged down from the middle; before the release, both panes' lists keep three
/// rows (the lower one is the smaller).
#[test]
fn the_stacked_cap_follows_the_divider_as_it_is_dragged() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.set_stacked(true);
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    show_look(&window, 1, 100);
    let shares = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&shares);
    window.on_split_changed(move |share| record.borrow_mut().push(share));
    let (top_at, top) = shown_pane(&window, "왼쪽 패널");
    let (bottom_at, bottom) = shown_pane(&window, "오른쪽 패널");
    let gap = bottom_at.y - (top_at.y + top.height);
    let grip = LogicalPosition::new(
        top_at.x + top.width / 2.0,
        top_at.y + top.height + gap / 2.0,
    );
    let room = top.height + bottom.height;
    pointer(&window, "press", grip);
    for step in 1..=4 {
        let y = grip.y + room * 0.1 * f32::from(u8::try_from(step).expect("a step")) / 4.0;
        pointer(&window, "move", LogicalPosition::new(grip.x, y));
    }
    slint::platform::update_timers_and_animations();
    assert!(shares.borrow().is_empty(), "the divider is still held");
    let (_, top) = shown_pane(&window, "왼쪽 패널");
    let (_, bottom) = shown_pane(&window, "오른쪽 패널");
    assert!(bottom.height < top.height, "the divider moved down");
    let row = ui_bridge::shown_theme(&window).size.row_height;
    for list in labelled(&window, "항목 목록", AccessibleRole::List) {
        let height = list.size().height;
        assert!(
            height >= 3.0 * row - 0.01,
            "a pane's list is {height}px mid-drag, rows of {row}px"
        );
    }
    let view = docked_panel_view(&window, 800.0);
    assert!(
        !panel_line_shows(&window, &filled_job_panel_lines()[7], view),
        "the panel is cut to its height"
    );
}

/// The job panel's content of `case` in `the_stacked_divider_stays_under_the_pointer…`: one that
/// wants more than its cap all the way ("capped", `fill_job_panel`), a job running and one
/// waiting, which the cap holds only some way down ("partly"), or none.
fn job_panel_of(window: &MainWindow, case: &str) {
    let jobs = |rows: Vec<JobRowView>| ModelRc::from(Rc::new(slint::VecModel::from(rows)));
    window.set_recent_rows(ModelRc::from(Rc::new(
        slint::VecModel::<RecentRowView>::default(),
    )));
    window.set_recent_open(false);
    window.set_history_title("".into());
    window.set_history_open(false);
    window.set_history_rows(ModelRc::from(Rc::new(
        slint::VecModel::<HistoryRowView>::default(),
    )));
    match case {
        "capped" => fill_job_panel(window),
        "partly" => {
            window.set_job_rows(jobs(vec![JobRowView {
                current: "a.bin".into(),
                graphed: true,
                ..job_row("복사 중")
            }]));
            window.set_job_queue(jobs(vec![waiting_row("복사 · b → 백업", false, false)]));
        }
        _ => {
            window.set_job_rows(jobs(Vec::new()));
            window.set_job_queue(jobs(Vec::new()));
        }
    }
}

/// One move of `the_stacked_divider_stays_under_the_pointer…`, `d` px from the middle on the way
/// `down` or up, with the job panel of `case`. From the upper pane's height and the panel's at
/// the press (`start`), the panel's before the move (`last`), and what the move shows (`now`: the
/// upper pane's height, its list's, the lower list's and the panel's): the divider is within 1px
/// of where the pointer takes it, or stopped above it at the upper pane's three rows of `row`;
/// the panel moved the drag's way or not at all; with the capped panel both lists keep three
/// rows. Whether the drag stopped there.
fn divider_move_holds(
    case: &str,
    (d, down): (i8, bool),
    start: (f32, f32),
    last: f32,
    now: (f32, f32, f32, f32),
    row: f32,
) -> bool {
    let what = format!("{case}, {d}px from the middle");
    let (upper, upper_list, lower_list, panel) = now;
    let wanted = start.0 + f32::from(d);
    let at_three_rows = (upper_list - 3.0 * row).abs() < 0.5;
    assert!(
        (upper - wanted).abs() <= 1.0 || (wanted < upper && at_three_rows),
        "{what}: the upper pane is {upper}px for {wanted}px"
    );
    let stopped = wanted < upper - 1.0;
    assert!(
        !stopped || case != "none",
        "{what}: no panel stops the divider"
    );
    if down {
        assert!(
            panel <= last + 0.01,
            "{what}: the panel grew, {last} to {panel}"
        );
    } else {
        assert!(
            panel >= last - 0.01,
            "{what}: the panel shrank, {last} to {panel}"
        );
    }
    if case == "capped" {
        assert!(
            upper_list >= 3.0 * row - 0.01 && lower_list >= 3.0 * row - 0.01,
            "{what}: the lists are {upper_list}px and {lower_list}px, rows of {row}px"
        );
    }
    // What the case is: the capped panel gives up room from the first pixel down, the other only
    // some way down.
    if d == 1 {
        assert_eq!(panel < start.1 - 0.5, case == "capped", "{what}");
    } else if d == 100 && down {
        assert_eq!(panel < start.1 - 0.5, case != "none", "{what}");
    }
    stopped
}

/// One pane above the other, the divider stays under the pointer as it is dragged, and nothing
/// moves as it is let go (LAY-02, LAY-09): 1280×800, 보통 + 100 %, the divider dragged from the
/// middle 1px a move, 100px down and then 200px up, with a job panel that wants more than its cap
/// all the way, one that the cap holds only some way down, and none. After each move the divider
/// is within 1px of where the pointer takes it, or above that at the line that leaves the upper
/// pane three rows, where the drag stops while the panel is above its floor (and not without a
/// panel); the panel's height moves one way only down, and one way only up; with the capped
/// panel both lists keep three rows all along; and at the release nothing moves by more than
/// 1px (Rust keeps the share in thousandths, as the controller here).
#[test]
fn the_stacked_divider_stays_under_the_pointer_and_still_as_it_is_let_go() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(1280.0, 800.0));
    window.set_stacked(true);
    panes_with_default_columns(&window);
    show_look(&window, 1, 100);
    let shares = Rc::new(RefCell::new(Vec::new()));
    let record = Rc::clone(&shares);
    let weak = window.as_weak();
    window.on_split_changed(move |share| {
        record.borrow_mut().push(share);
        let mut layout = Layout::default();
        layout.set_share(f64::from(share));
        weak.unwrap().set_split_share(layout.share());
    });
    let size = ui_bridge::shown_theme(&window).size;
    let row = size.row_height;
    let find = |label: &str, role| labelled(&window, label, role);
    let panes = [
        find("왼쪽 패널", AccessibleRole::Groupbox).remove(0),
        find("오른쪽 패널", AccessibleRole::Groupbox).remove(0),
    ];
    let mut lists = find("항목 목록", AccessibleRole::List);
    lists.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
    assert_eq!(lists.len(), 2);
    // The upper pane's height, its list's height, the lower list's, and the job panel's: from
    // `gap-m` under the lower pane to the window's foot (`docked_panel_view`).
    let measure = || {
        let end = panes[1].absolute_position().y + panes[1].size().height;
        (
            panes[0].size().height,
            lists[0].size().height,
            lists[1].size().height,
            800.0 - (end + size.gap_m),
        )
    };
    for case in ["capped", "partly", "none"] {
        job_panel_of(&window, case);
        window.set_split_share(0.5);
        slint::platform::update_timers_and_animations();
        shares.borrow_mut().clear();
        let (top_at, top) = shown_pane(&window, "왼쪽 패널");
        let (bottom_at, _) = shown_pane(&window, "오른쪽 패널");
        let gap = bottom_at.y - (top_at.y + top.height);
        let grip = LogicalPosition::new(
            top_at.x + top.width / 2.0,
            top_at.y + top.height + gap / 2.0,
        );
        let (start, _, _, start_panel) = measure();
        pointer(&window, "press", grip);
        let mut last_panel = start_panel;
        let mut stopped = false;
        let downs = (1..=100_i8).map(|d| (d, true));
        let ups = (-100..100_i8).rev().map(|d| (d, false));
        for (d, down) in downs.chain(ups) {
            pointer(
                &window,
                "move",
                LogicalPosition::new(grip.x, grip.y + f32::from(d)),
            );
            slint::platform::update_timers_and_animations();
            let now = measure();
            stopped |=
                divider_move_holds(case, (d, down), (start, start_panel), last_panel, now, row);
            last_panel = now.3;
        }
        assert_eq!(
            stopped,
            case != "none",
            "{case}: the drag stopped above the middle"
        );
        assert!(
            shares.borrow().is_empty(),
            "{case}: the divider is still held"
        );
        let held = measure();
        pointer(
            &window,
            "release",
            LogicalPosition::new(grip.x, grip.y - 100.0),
        );
        slint::platform::update_timers_and_animations();
        assert_eq!(
            shares.borrow().len(),
            1,
            "{case}: Rust is told at the release"
        );
        let let_go = measure();
        assert!(
            (let_go.0 - held.0).abs() <= 1.0 && (let_go.3 - held.3).abs() <= 1.0,
            "{case}: at the release the divider went from {} to {}px, the panel from {} to {}px",
            held.0,
            let_go.0,
            held.3,
            let_go.3
        );
    }
}

/// The job panel under the panes shows the keys' line again as its room shrinks (LAY-09):
/// 1280×800, one pane above the other, 보통 + 100 %, the panel wanting more than its cap; the
/// keys go down to the last record of 되돌리기 기록, at the panel's foot, and the window then
/// shrinks to 1280×760 and the panel with it: the line shows whole again (measured).
#[test]
fn the_docked_job_panel_shows_the_keys_line_again_as_its_room_shrinks() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(1280.0, 800.0));
    window.set_stacked(true);
    panes_with_default_columns(&window);
    fill_job_panel(&window);
    show_look(&window, 1, 100);
    let lines = filled_job_panel_lines();
    window.set_panel_button(0);
    window.invoke_focus_panel();
    let view = docked_panel_view(&window, 800.0);
    for (line, shown) in lines.iter().enumerate() {
        window.set_panel_line(i32::try_from(line).expect("a line"));
        slint::platform::update_timers_and_animations();
        assert!(
            panel_line_shows(&window, shown, view),
            "the keys' line {line} shows"
        );
    }
    window.window().set_size(LogicalSize::new(1280.0, 760.0));
    slint::platform::update_timers_and_animations();
    let smaller = docked_panel_view(&window, 760.0);
    assert!(
        smaller.1 - smaller.0 < view.1 - view.0 - 30.0,
        "the panel's room shrank from {}px to {}px",
        view.1 - view.0,
        smaller.1 - smaller.0
    );
    assert!(
        panel_line_shows(&window, &lines[7], smaller),
        "the keys' line shows again"
    );
}

/// The floating job window shows the keys' line again as it shrinks (LAY-09): eight jobs running
/// in a window of 520×600 at 보통 + 100 %, the keys gone down to the last one, at the window's
/// foot; at 520×460 that line shows whole again (measured).
#[test]
fn the_job_window_shows_the_keys_line_again_as_it_shrinks() {
    i_slint_backend_testing::init_no_event_loop();
    let own = ui_bridge::new_job_window().expect("JobWindow builds");
    ui_bridge::follow_theme(&own);
    own.window().set_size(LogicalSize::new(520.0, 600.0));
    let running: Vec<JobRowView> = (1..=8)
        .map(|n| JobRowView {
            current: format!("f{n}.bin").into(),
            ..job_row(&format!("복사 중 {n}"))
        })
        .collect();
    own.set_job_rows(ModelRc::from(Rc::new(slint::VecModel::from(running))));
    own.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    // The line of job `n` shows whole in a window `height` tall: its name and its file.
    let line_shows = |n: i32, height: f32| {
        let in_view = |element: &ElementHandle| {
            let (at, size) = (element.absolute_position(), element.size());
            at.y >= 0.0 && at.y + size.height <= height
        };
        labelled_in(&own, &format!("복사 중 {n}"), AccessibleRole::Text)
            .iter()
            .any(in_view)
            && labelled_in(&own, &format!("f{n}.bin"), AccessibleRole::Text)
                .iter()
                .any(in_view)
    };
    assert!(!line_shows(8, 600.0));
    for line in 0..8 {
        own.set_panel_line(line);
        own.set_panel_button(0);
        slint::platform::update_timers_and_animations();
        assert!(line_shows(line + 1, 600.0), "the keys' line {line} shows");
    }
    own.window().set_size(LogicalSize::new(520.0, 460.0));
    slint::platform::update_timers_and_animations();
    assert!(line_shows(8, 460.0), "the keys' line shows again");
}

/// A press beside the menu the app draws (THEME-07) closes it and goes no further, as the
/// menus Slint and the systems drew did: the button pressed does nothing, with either mouse
/// button, and once the menu has closed a press does what it does; a press on the 보기 button
/// closes the menu without opening it again. While it shows, the menu has every key: a lone Alt
/// (which winit sends on Windows as an owned job window opens), F10 and a letter no item starts
/// with neither close it nor reach the window; Esc closes it, and the keys are the window's again.
#[test]
fn a_press_beside_the_menu_closes_it_and_goes_no_further() {
    use slint::platform::PointerEventButton;
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_command(move |name| record.note(name.to_string()));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _, _| {
        record.note(format!("key {text}"));
        true
    });
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    let shows = || !menu_panels(&window).is_empty();
    let new_folder = labelled(&window, "새 폴더", AccessibleRole::Button).remove(0);
    for pressed in [PointerEventButton::Left, PointerEventButton::Right] {
        button.invoke_accessible_default_action();
        assert!(shows());
        new_folder.mock_single_click(pressed);
        assert!(!shows(), "{pressed:?}");
        assert_eq!(calls.take(), Vec::<String>::new(), "{pressed:?}");
    }
    new_folder.mock_single_click(PointerEventButton::Left);
    assert_eq!(calls.take(), ["new-folder"]);
    button.invoke_accessible_default_action();
    button.mock_single_click(PointerEventButton::Left);
    assert!(!shows());
    assert_eq!(calls.take(), Vec::<String>::new());

    button.invoke_accessible_default_action();
    press(&window, Key::Alt);
    press(&window, Key::F10);
    chord(&window, &["q"]);
    press(&window, Key::Tab);
    assert!(shows());
    assert_eq!(calls.take(), Vec::<String>::new());
    press(&window, Key::Escape);
    assert!(!shows());
    chord(&window, &["a"]);
    assert_eq!(calls.take(), ["key a"]);
}

/// Where the panels of the menu the app draws go (`MenuPlace`), with numbers: a menu under a button
/// starts at the button's left edge, or, with no room at its right, ends at the button's right
/// edge (not wholly left of it), and lies inside the window where neither fits. A sub-menu goes at
/// its menu's right, else at its left, else as far right as it fits; the sub-menu of a panel that
/// went at the left of its own goes on at the left while it fits. A panel starts at its point,
/// or ends there, or lies as low as it fits; one taller than the window but its gaps takes them,
/// evenly above and below.
#[test]
fn a_menu_s_panels_go_where_they_fit() {
    let window = window();
    let place = window.global::<MenuPlace<'_>>();
    let (room, pad) = (900.0, 4.0);
    // Under a button 80 wide at 100: room at its right.
    assert_eq!(place.invoke_from_x(100.0, 80.0, 300.0, room, pad), 100.0);
    // At 700 the window ends first: the menu ends where the button does, at 780.
    assert_eq!(place.invoke_from_x(700.0, 80.0, 300.0, room, pad), 480.0);
    // A button the window has cut: the menu inside the window.
    assert_eq!(place.invoke_from_x(1000.0, 80.0, 300.0, room, pad), 596.0);
    // Neither way fits: from the window's gap.
    assert_eq!(place.invoke_from_x(100.0, 80.0, 300.0, 350.0, pad), 4.0);
    // A sub-menu 200 wide beside a menu 300 wide: at its right, at its left, as far right as fits.
    assert_eq!(place.invoke_beside(100.0, 300.0, 200.0, room, pad), 398.0);
    assert_eq!(place.invoke_beside(500.0, 300.0, 200.0, room, pad), 302.0);
    assert_eq!(place.invoke_beside(100.0, 700.0, 200.0, room, pad), 696.0);
    // Beside a panel that went at the left of its own: at its left while it fits, though its
    // right has room; else at its right, as for the others.
    assert_eq!(
        place.invoke_beside_going(300.0, 150.0, 200.0, room, pad, true),
        102.0
    );
    assert_eq!(
        place.invoke_beside_going(300.0, 150.0, 200.0, room, pad, false),
        448.0
    );
    assert_eq!(
        place.invoke_beside_going(100.0, 150.0, 200.0, room, pad, true),
        248.0
    );

    let room = 560.0;
    // A panel 200 tall from a point: below it, above it, as low as it fits.
    assert_eq!(place.invoke_from_y(100.0, 200.0, room, pad), 100.0);
    assert_eq!(place.invoke_from_y(500.0, 200.0, room, pad), 300.0);
    assert_eq!(place.invoke_from_y(300.0, 400.0, room, pad), 156.0);
    // Taller than the window but its gaps: into them, evenly, up to the window's height.
    assert_eq!(place.invoke_from_y(40.0, 552.0, room, pad), 4.0);
    assert_eq!(place.invoke_from_y(40.0, 556.0, room, pad), 2.0);
    assert_eq!(place.invoke_from_y(40.0, 560.0, room, pad), 0.0);
    // A sub-menu's first row level with its row (a `pad` below the panel's top), raised to end
    // inside the window, and taking the gaps the same way.
    assert_eq!(place.invoke_level_with(104.0, 200.0, room, pad), 100.0);
    assert_eq!(place.invoke_level_with(504.0, 200.0, room, pad), 356.0);
    assert_eq!(place.invoke_level_with(0.0, 200.0, room, pad), 4.0);
    assert_eq!(place.invoke_level_with(300.0, 556.0, room, pad), 2.0);
    assert_eq!(place.invoke_level_with(300.0, 560.0, room, pad), 0.0);
}

/// The menu the app draws closes as the window loses the system's focus (another window comes to
/// the front), as the systems' menus do, and the keys go back where they were. Shown as the
/// window changes its size, it stays inside it at once: its panels move, their heights follow,
/// and the keyed item stays in view.
#[test]
fn the_menu_the_app_draws_closes_with_the_window_s_focus_and_follows_its_size() {
    let window = window();
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    assert!(window.get_app_menu_shows());
    window
        .window()
        .dispatch_event(WindowEvent::WindowActiveChanged(false));
    slint::platform::update_timers_and_animations();
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1));
    slint::platform::update_timers_and_animations();
    assert!(
        !window.get_app_menu_shows(),
        "closed with the window's focus"
    );
    assert!(menu_panels(&window).is_empty());
    window
        .window()
        .dispatch_event(WindowEvent::WindowActiveChanged(true));
    slint::platform::update_timers_and_animations();

    // 설정 open, its last item keyed: taller than the smaller windows below.
    window.set_removal_offer(2);
    let last = "제거 프로그램 열기";
    button.invoke_accessible_default_action();
    key_to_item(&window, "설정");
    press(&window, Key::RightArrow);
    press(&window, Key::End);
    key_to_item(&window, last);
    for (width, height) in [(900.0, 400.0), (1000.0, 300.0), (1280.0, 800.0)] {
        window.window().set_size(LogicalSize::new(width, height));
        slint::platform::update_timers_and_animations();
        assert!(window.get_app_menu_shows(), "open at {width}×{height}");
        let panels = menu_panels(&window);
        assert_eq!(panels.len(), 2);
        for panel in panels {
            let (at, size) = (panel.absolute_position(), panel.size());
            assert!(
                at.x >= 0.0
                    && at.x + size.width <= width
                    && at.y >= 0.0
                    && at.y + size.height <= height,
                "{at:?} {size:?} in {width}×{height}"
            );
        }
        let end = menu_item_end(&window, last);
        assert!(end <= height, "{last} ends at {end} of {height}");
    }
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    assert!(menu_panels(&window).is_empty());
}

/// The screen readers hear the item the keys are on: the keys of the menu the app draws, which
/// have the focus while it shows, say it (its name, its key, its mark and its sub-menu, its place
/// among the items of its panel), and with none, the name of the panel the keys are in.
#[test]
fn the_keys_of_the_menu_the_app_draws_say_the_keyed_item() {
    let window = window();
    ui_bridge::show_shortcuts(&window, Os::CURRENT);
    let keys = || {
        ElementHandle::find_by_element_id(&window, "AppMenu::keys")
            .next()
            .expect("the menu's keys")
    };
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    let items = |panel: usize| {
        menu_panels(&window)[panel]
            .query_descendants()
            .match_accessible_role(AccessibleRole::ListItem)
            .find_all()
            .into_iter()
            .filter(|row| {
                row.accessible_label()
                    .is_some_and(|label| !label.is_empty())
            })
            .collect::<Vec<_>>()
    };
    let count = items(0).len();
    let said = |label: &str, index: Option<usize>, count: usize| {
        let keys = keys();
        assert_eq!(keys.accessible_role(), Some(AccessibleRole::ListItem));
        assert_eq!(keys.accessible_label().as_deref(), Some(label));
        assert_eq!(keys.accessible_item_selected(), Some(index.is_some()));
        assert_eq!(keys.accessible_item_index(), index);
        assert_eq!(keys.accessible_item_count(), Some(count));
    };
    let title = menu_panels(&window)[0]
        .accessible_label()
        .expect("the menu's name")
        .to_string();
    said(&title, None, count);
    press(&window, Key::DownArrow);
    let first = items(0).remove(0);
    let first_title = first.accessible_label().expect("a name").to_string();
    said(&first_title, Some(0), count);
    assert_eq!(keys().accessible_expandable(), Some(true));
    assert_eq!(keys().accessible_expanded(), Some(false));
    press(&window, Key::DownArrow);
    let second = items(0).remove(1);
    said(&second.accessible_label().expect("a name"), Some(1), count);
    // A checked item with its key, in the menu itself.
    key_to_item(&window, "숨김 파일 보기");
    let hidden = items(0)
        .into_iter()
        .position(|row| row.accessible_label().as_deref() == Some("숨김 파일 보기"))
        .expect("숨김 파일 보기");
    said("숨김 파일 보기", Some(hidden), count);
    let row = &items(0)[hidden];
    assert_eq!(keys().accessible_checkable(), Some(true));
    assert_eq!(keys().accessible_checked(), row.accessible_checked());
    assert_eq!(
        keys().accessible_description(),
        row.accessible_description()
    );
    assert!(
        !keys()
            .accessible_description()
            .unwrap_or_default()
            .is_empty()
    );
    // In a sub-menu that opened with nothing keyed: its name; then its first item.
    key_to_item(&window, "테마");
    press(&window, Key::RightArrow);
    let count = items(1).len();
    said("테마", None, count);
    assert_eq!(
        menu_panels(&window)[1].accessible_label().as_deref(),
        Some("테마")
    );
    press(&window, Key::DownArrow);
    let first = items(1).remove(0);
    said(&first.accessible_label().expect("a name"), Some(0), count);
    assert_eq!(keys().accessible_checked(), first.accessible_checked());
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
}

/// The menu the app draws (THEME-07) stays inside the window: under its button where `MenuPlace`
/// puts a menu that wide; taller than the window, a menu scrolls, with the wheel turned over it
/// and with the keys, which keep the keyed item in view; a sub-menu with no room at its menu's
/// right opens at its left, and ends inside the window. That one is the 테마 of the menu F10
/// opens with the toolbar hidden, under a place 260px wide ending a `gap-l` from the window's
/// right edge: a menu and a sub-menu are each at least `10 × font-body` wide, more together than
/// that place and its gap, so the sub-menu has no room at the right whatever the font.
#[test]
fn the_menu_the_app_draws_stays_inside_the_window() {
    let window = window();
    ui_bridge::follow_theme(&window);
    window.invoke_show_theme();
    window.set_density(2);
    window.set_font_scale(130);
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    slint::platform::update_timers_and_animations();
    let theme = window.global::<Theme<'_>>();
    let (font, gap_l, pad) = (theme.get_font_body(), theme.get_gap_l(), theme.get_gap_xs());
    let button = labelled(&window, "보기", AccessibleRole::Button).remove(0);
    button.invoke_accessible_default_action();
    let panel = menu_panels(&window).remove(0);
    let (at, size) = (panel.absolute_position(), panel.size());
    let (b, bw) = (button.absolute_position(), button.size().width);
    assert_eq!(
        at.x,
        window
            .global::<MenuPlace<'_>>()
            .invoke_from_x(b.x, bw, size.width, 900.0, pad),
        "the menu under its button at {b:?}, {bw} wide"
    );
    assert!(
        at.y >= 0.0 && at.y + size.height <= 560.0,
        "{at:?} {size:?}"
    );
    let first = menu_rows(&window).remove(0);
    let top = first.absolute_position().y;
    // The wheel turned toward the user brings the items below into view.
    window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0),
            delta_x: 0.0,
            delta_y: -60.0,
        });
    assert!(first.absolute_position().y < top, "the menu scrolls");
    // Home keys the first item, and it shows again where it was; End the last, which shows whole.
    press(&window, Key::Home);
    assert_eq!(first.accessible_item_selected(), Some(true));
    assert_eq!(first.absolute_position().y, top);
    press(&window, Key::End);
    let last = menu_rows(&window)
        .pop()
        .and_then(|row| row.accessible_label())
        .expect("the menu has items");
    menu_item_end(&window, &last);
    press(&window, Key::Escape);
    assert!(menu_panels(&window).is_empty());

    window.set_show_toolbar(false);
    slint::platform::update_timers_and_animations();
    window.invoke_show_view_menu();
    key_to_item(&window, "테마");
    press(&window, Key::RightArrow);
    let panels = menu_panels(&window);
    assert_eq!(panels.len(), 2);
    let (menu, sub) = (&panels[0], &panels[1]);
    let (m, s) = (menu.absolute_position(), sub.absolute_position());
    let (mw, sw) = (menu.size().width, sub.size().width);
    // From the tokens: the two together are wider than the place and its gap, and a sub-menu
    // wider than the gap alone, so neither where the menu starts nor where it ends leaves room.
    assert!(20.0 * font > 260.0 + gap_l + 2.0 - pad, "{font} {gap_l}");
    assert!(mw >= 10.0 * font && sw >= 10.0 * font, "{mw} {sw} {font}");
    assert!(
        m.x + mw - 2.0 + sw > 900.0 - pad,
        "no room at its right: {m:?} {mw} {sw}"
    );
    if m.x - sw + 2.0 >= pad {
        assert_eq!(
            s.x,
            m.x - sw + 2.0,
            "the sub-menu opens left of its menu at {m:?}"
        );
    }
    assert!(s.x >= 0.0 && s.x + sw <= 900.0, "{s:?}");
    assert!(s.y >= 0.0 && s.y + sub.size().height <= 560.0, "{s:?}");
    for _ in 0..2 {
        press(&window, Key::Escape);
    }
    assert!(menu_panels(&window).is_empty());
}

/// A window that notes each call of the window of 바꾸기 (CONV).
fn convert_window() -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_convert_edited(move |field, text| record.note(format!("{field}: {text}")));
    let record = calls.clone();
    window.on_convert_shown(move |on| record.note(format!("shown {on}")));
    let record = calls.clone();
    window.on_convert_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    (window, calls)
}

/// Opens the window of 바꾸기 that asks for a password (`lock`) or for pages, with `texts` in its fields.
fn ask_to_convert(window: &MainWindow, lock: bool, texts: [&str; 2], shown: bool) {
    window.set_dialog(DialogKind::None);
    slint::platform::update_timers_and_animations();
    window.set_convert_view(ConvertView {
        serial: window.get_convert_view().serial + 1,
        items: "문서.pdf".into(),
        lock,
        texts: ModelRc::from(texts.map(SharedString::from)),
        wrong: ModelRc::from([false; 2]),
        shown,
        ok_enabled: true,
        ..ConvertView::default()
    });
    window.set_dialog(DialogKind::Convert);
    slint::platform::update_timers_and_animations();
}

/// The window of 바꾸기 by the keys alone: Tab goes round what shows, and what the pages have no use for
/// is passed by.
#[test]
fn the_convert_window_is_filled_by_the_keys() {
    let (window, calls) = convert_window();
    ask_to_convert(&window, false, ["1", ""], false);
    let tab = |window: &MainWindow| {
        press(window, Key::Tab);
        slint::platform::update_timers_and_animations();
    };
    chord(&window, &["2"]);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["0: 2", "accepted"]);
    for call in ["cancelled", "accepted"] {
        tab(&window);
        press(&window, Key::Return);
        assert_eq!(calls.take(), [call]);
    }
    tab(&window);
    chord(&window, &["3"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["0: 3", "cancelled"]);

    ask_to_convert(&window, true, ["", ""], false);
    chord(&window, &["a"]);
    tab(&window);
    chord(&window, &["b"]);
    tab(&window);
    chord(&window, &[" "]);
    assert_eq!(calls.take(), ["0: a", "1: b", "shown true"]);
    for call in ["cancelled", "accepted"] {
        tab(&window);
        press(&window, Key::Return);
        assert_eq!(calls.take(), [call]);
    }
}

/// The window of 바꾸기 fits the smallest window, shows only the fields it asks for, and a password as
/// dots, to a screen reader too, until 암호 표시.
#[test]
fn the_convert_window_shows_what_it_asks_for() {
    let field = |window: &MainWindow, label: &str| {
        ElementHandle::find_by_accessible_label(window, label)
            .find(|field| field.accessible_role() == Some(AccessibleRole::TextInput))
    };
    let said = |window: &MainWindow, label: &str| {
        let value = field(window, label).and_then(|field| field.accessible_value());
        value.map(|value| value.to_string())
    };
    let (window, _calls) = convert_window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    ask_to_convert(&window, false, ["1-3", ""], false);
    assert_eq!(said(&window, "쪽").as_deref(), Some("1-3"));
    let gone = field(&window, "암호 확인");
    assert!(gone.is_none_or(|field| field.size().height == 0.0 || field.size().width == 0.0));
    for (shown, dots) in [(false, true), (true, false)] {
        ask_to_convert(&window, true, ["secret", "secret"], shown);
        for label in ["암호", "암호 확인"] {
            let value = said(&window, label).expect("a value");
            assert_eq!(!value.contains("secret"), dots, "{label}: {value}");
            let field = field(&window, label).expect("the field");
            let (at, size) = (field.absolute_position(), field.size());
            assert!(at.x > 0.0 && at.x + size.width < 900.0 && size.width > 200.0);
            assert!(at.y > 0.0 && at.y + size.height < 560.0 && size.height > 20.0);
        }
    }
}

/// A window that notes each call of the settings of AI, with the way of its keys as the app has it.
fn ai_window() -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_ai_chosen(move |name, at| record.note(format!("{name} {at}")));
    let record = calls.clone();
    window.on_ai_key_given(move |key| record.note(format!("key {key}")));
    window.on_ai_stop_after(|stops, stop, step| {
        let stops: Vec<i32> = stops.iter().collect();
        ui_bridge::ai_stop_after(&stops, stop, step)
    });
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    (window, calls)
}

/// A state whose settings of AI are open, for `service` with a key or without one, and two folders that are
/// never sent, one of which is not there.
fn ai_state(service: Service, is_keyed: bool) -> AppState {
    let folder = |name: &str| {
        VPath::local(std::env::temp_dir().join(name)).expect("a folder of this system")
    };
    let (mut state, _) = AppState::new(folder("one"), folder("two"), None);
    let folders = ["생활기록부", "건강 기록"].map(folder);
    let _ = state.set_ai_settings(AiSettings {
        on: true,
        service,
        keyed: if is_keyed { vec![service] } else { Vec::new() },
        never: NeverList::Known(folders.iter().map(ToString::to_string).collect()),
        ..AiSettings::default()
    });
    let look = state
        .open_ai_settings()
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Ai(AiTask::Look { number, .. }) => Some(number),
            _ => None,
        });
    state.ai_missing_known(look.expect("it looks"), vec![folders[1].clone()]);
    state
}

/// Shows the settings of `state` in `lang`.
fn show_ai(window: &MainWindow, state: &AppState, lang: Lang) {
    ui_bridge::speak_in(window, &Localizer::new(lang));
    let view = speaking(lang, || ui_bridge::ai_view(state, true));
    window.set_ai_view(view.expect("they are open"));
    window.set_dialog(DialogKind::Ai);
    settle();
}

/// The element of the settings of AI that the keys are on at `stop`.
fn ai_stop(window: &MainWindow, words: &Localizer, stop: i32) -> ElementHandle {
    use AccessibleRole::{Button, Checkbox, RadioGroup, TextInput};
    let view = window.get_ai_view();
    let say = |key: &str| words.text(key, &[]);
    let page = |step: String| format!("{} ({step})", say("ai-open-page"));
    let help = |at| view.buttons.row_data(at).unwrap_or_default().to_string();
    let (label, role) = match stop {
        0 => (say("ai-on"), Checkbox),
        1 => (say("ai-company"), RadioGroup),
        2 => (page(say("ai-step-join")), Button),
        3 => (page(view.step_pay.to_string()), Button),
        4 => (page(say("ai-step-key")), Button),
        5 => (say("ai-key"), TextInput),
        6 => (say("ai-key-stays"), Checkbox),
        7 => (say("ai-key-save"), Button),
        8 => (say("ai-key-again"), Button),
        9 if view.checking => (say("ai-stop"), Button),
        9 => (say("ai-key-check"), Button),
        10 => (say("ai-key-forget"), Button),
        11 => (help(0), Button),
        12 => (help(1), Button),
        13 => (say("ai-gemini-paid"), Checkbox),
        14 => (say("ai-grade"), RadioGroup),
        15 => (say("ai-never-add"), Button),
        16 => (say("common-close"), Button),
        _ => {
            let at = usize::try_from(stop - 20).expect("a folder");
            let folder = view.folders.row_data(at).expect("a folder").path;
            (format!("{} ({folder})", say("ai-never-remove")), Button)
        }
    };
    let mut found = labelled(window, &label, role);
    assert_eq!(found.len(), 1, "{stop}: {label}");
    found.remove(0)
}

/// The settings of AI in the smallest window with the largest text, in both languages and in high contrast,
/// for each company with a key and without one: nothing is wider than the window, 닫기 and the switch always
/// show, and what the keys are on comes into sight.
#[test]
fn the_settings_of_ai_fit_the_smallest_window() {
    let (window, calls) = ai_window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_density(2);
    window.set_font_scale(130);
    for is_high in [false, true] {
        if is_high {
            ui_bridge::show_theme(&window, &theme::Builtin::HighContrast.tokens());
        }
        for (lang, service, is_keyed) in Lang::ALL.into_iter().flat_map(|lang| {
            Service::ALL
                .into_iter()
                .flat_map(move |service| [false, true].map(|is_keyed| (lang, service, is_keyed)))
        }) {
            let words = Localizer::new(lang);
            let mut state = ai_state(service, is_keyed);
            if is_keyed {
                // No credit: the longest of what a check says has a button.
                let number = state
                    .ai_check(false)
                    .into_iter()
                    .find_map(|effect| match effect {
                        Effect::Ai(AiTask::Check { number, .. }) => Some(number),
                        _ => None,
                    });
                let checked = Checked {
                    has: None,
                    answers: Err(Trouble::NoCredit),
                };
                state.ai_checked(number.expect("a check"), service, Ok(checked));
            }
            window.set_dialog(DialogKind::None);
            settle();
            show_ai(&window, &state, lang);
            let of = format!("{lang:?} {service:?} {is_keyed} {is_high}");
            let dialog = ElementQuery::from_root(&window)
                .match_inherits("AiDialog")
                .find_first()
                .expect("the window of AI");
            let (at, size) = (dialog.absolute_position(), dialog.size());
            assert!(at.y >= 0.0 && at.y + size.height <= 560.0, "{of}");
            let right = at.x + size.width;
            assert!(at.x >= 0.0 && right <= 900.0, "{of}");
            for part in dialog.query_descendants().find_all() {
                let (from, width) = (part.absolute_position().x, part.size().width);
                assert!(
                    from >= at.x - 0.5 && from + width <= right + 0.5,
                    "{of}: {:?} is from {from} to {}",
                    part.accessible_label(),
                    from + width
                );
            }

            let view = window.get_ai_view();
            let stops: Vec<i32> = view.stops.iter().collect();
            assert_eq!(stops.contains(&5), !is_keyed, "{of}");
            assert_eq!(stops.contains(&9), is_keyed, "{of}");
            assert_eq!(stops.contains(&13), is_keyed && service == Service::Gemini);
            for stop in stops {
                // 저장 is off while its field is empty, and passed by.
                if stop == 7 {
                    continue;
                }
                let place = ai_stop(&window, &words, stop);
                let (top, height) = (place.absolute_position().y, place.size().height);
                assert!(
                    height > 20.0 && top >= at.y && top + height <= at.y + size.height,
                    "{of}: stop {stop} is from {top} to {}",
                    top + height
                );
                for always in [0, 16] {
                    let top = ai_stop(&window, &words, always).absolute_position().y;
                    assert!(top >= at.y && top < at.y + size.height, "{of}: {always}");
                }
                press(&window, Key::Tab);
                settle();
            }
            assert_eq!(calls.take(), Vec::<String>::new(), "{of}");
        }
    }
}

/// Whether all of `text` is in sight in the part of the settings of AI that scrolls. (What is wholly out of
/// it is not even found.)
fn ai_shows(window: &MainWindow, words: &Localizer, text: &str) -> bool {
    let above = ai_stop(window, words, 0);
    let above = above.absolute_position().y + above.size().height;
    let below = ai_stop(window, words, 16).absolute_position().y;
    let found = labelled(window, text, AccessibleRole::Text);
    assert!(found.len() <= 1, "{text}");
    found.first().is_some_and(|text| {
        let top = text.absolute_position().y;
        top >= above && top + text.size().height <= below
    })
}

#[test]
fn all_that_the_settings_of_ai_say_is_read_with_the_keys() {
    let (window, _) = ai_window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_font_scale(130);
    let words = Localizer::new(Lang::En);
    show_ai(&window, &ai_state(Service::Gemini, true), Lang::En);
    let shows = |key: &str| ai_shows(&window, &words, &words.text(key, &[]));
    let (first, last) = ("ai-intro-cost", "ai-network-ai");
    assert!(shows(first) && !shows(last));
    for (key, at_last) in [
        (Key::End, true),
        (Key::Home, false),
        // 닫기 is after all of it, and the switch before.
        (Key::Backtab, true),
        (Key::Tab, false),
    ] {
        press(&window, key);
        settle();
        assert_eq!((shows(first), shows(last)), (!at_last, at_last), "{key:?}");
    }
    for (key, at_last) in [(Key::PageDown, true), (Key::PageUp, false)] {
        press(&window, key);
        settle();
        assert!(
            !shows(first) && !shows(last),
            "{key:?} goes a part of the way"
        );
        for _ in 0..20 {
            press(&window, key);
        }
        settle();
        assert_eq!((shows(first), shows(last)), (!at_last, at_last), "{key:?}");
    }
}

/// What is said of a key is below its field, which may be all that shows of it.
#[test]
fn what_is_said_of_a_key_comes_into_sight() {
    let (window, _) = ai_window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    window.set_density(2);
    window.set_font_scale(130);
    for (lang, is_keyed) in Lang::ALL
        .into_iter()
        .flat_map(|lang| [(lang, false), (lang, true)])
    {
        let words = Localizer::new(lang);
        let mut state = ai_state(Service::Claude, is_keyed);
        window.set_dialog(DialogKind::None);
        settle();
        show_ai(&window, &state, lang);
        let steps = if is_keyed { 2 } else { 5 };
        for _ in 0..steps {
            press(&window, Key::Tab);
            settle();
        }
        if is_keyed {
            let number = state.ai_check(false).into_iter().find_map(|effect| {
                if let Effect::Ai(AiTask::Check { number, .. }) = effect {
                    Some(number)
                } else {
                    None
                }
            });
            let checked = Checked {
                has: None,
                answers: Err(Trouble::NoCredit),
            };
            state.ai_checked(number.expect("a check"), Service::Claude, Ok(checked));
        } else {
            state.ai_key_refused(BadKeyText::Odd);
        }
        show_ai(&window, &state, lang);
        let note = window.get_ai_view().note;
        assert!(!note.is_empty(), "{lang:?} {is_keyed}");
        assert!(ai_shows(&window, &words, &note), "{lang:?}: {note}");
    }
}

/// Tab goes round everything there is, Shift+Tab back, and each does what it says by the keys alone.
#[test]
fn the_settings_of_ai_are_used_by_the_keys() {
    let (window, calls) = ai_window();
    let tab = || {
        press(&window, Key::Tab);
        settle();
    };
    let back = || {
        press_shifted(&window, Key::Tab);
        settle();
    };
    show_ai(&window, &ai_state(Service::Gemini, false), Lang::Ko);
    // (↑ at the first and ↓ at the last of a few stay there: the choice is the same.)
    press(&window, Key::Return);
    assert_eq!(
        calls.take(),
        Vec::<String>::new(),
        "a box is turned by Space"
    );
    let mut done = Vec::new();
    for _ in 0..13 {
        chord(&window, &[" "]);
        done.extend(calls.take());
        press(&window, Key::DownArrow);
        done.extend(calls.take());
        tab();
    }
    let round = [
        "switch 0",
        "company 2",
        "page 0",
        "page 1",
        "page 2",
        "stays 0",
        "key  ",
        "grade 1",
        "remove 0",
        "remove 1",
        "add 0",
        "cancelled",
    ];
    // The blank in the field turned 저장 on, and it was given with it: what it is, Rust says.
    assert_eq!(done, round);
    back();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"], "the other way round the end");

    // With a key there is no field, and a check can be stopped.
    let mut state = ai_state(Service::Gemini, true);
    window.set_dialog(DialogKind::None);
    settle();
    show_ai(&window, &state, Lang::Ko);
    let mut done = Vec::new();
    for _ in 0..11 {
        chord(&window, &[" "]);
        done.extend(calls.take());
        tab();
    }
    let round = [
        "switch 0",
        "check 0",
        "again 0",
        "forget 0",
        "paid 0",
        "remove 0",
        "remove 1",
        "add 0",
        "cancelled",
    ];
    assert_eq!(done, round);
    let _ = state.ai_check(false);
    show_ai(&window, &state, Lang::Ko);
    tab();
    tab();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["stop 0"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// 키 확인 asks a company with a key that costs money, and comes under the keys by itself once the key is
/// kept. Enter that is pressed twice or held on the field was not for it, and neither was one for 멈추기 that
/// came as the check ended.
#[test]
fn enter_twice_or_held_asks_no_company() {
    let (window, calls) = ai_window();
    let none = Vec::<String>::new();
    let enter: SharedString = special(Key::Return).into();
    let hold = |text: &SharedString| {
        for _ in 0..3 {
            let text = text.clone();
            let event = WindowEvent::KeyPressRepeated { text };
            window.window().dispatch_event(event);
            settle();
        }
    };
    let wait = || {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(2));
        slint::platform::update_timers_and_animations();
    };
    let give = || {
        window.set_dialog(DialogKind::None);
        settle();
        show_ai(&window, &ai_state(Service::Claude, false), Lang::Ko);
        for _ in 0..5 {
            press(&window, Key::Tab);
            settle();
        }
        chord(&window, &["k"]);
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: enter.clone(),
        });
        assert_eq!(calls.take(), ["key k"]);
        // It is kept within a moment.
        show_ai(&window, &ai_state(Service::Claude, true), Lang::Ko);
    };
    give();
    hold(&enter);
    wait();
    hold(&enter);
    assert_eq!(calls.take(), none, "it is held");
    window.window().dispatch_event(WindowEvent::KeyReleased {
        text: enter.clone(),
    });
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["check 0"], "the keys are there");

    give();
    press(&window, Key::Return);
    assert_eq!(calls.take(), none, "it is pressed twice");
    // Who has moved the keys knows where they are.
    press(&window, Key::Tab);
    settle();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["again 0"]);

    let mut state = ai_state(Service::Claude, true);
    let _ = state.ai_check(false);
    show_ai(&window, &state, Lang::Ko);
    press_shifted(&window, Key::Tab);
    settle();
    wait();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["stop 0"]);
    let _ = state.ai_check_stopped();
    show_ai(&window, &state, Lang::Ko);
    press(&window, Key::Return);
    assert_eq!(calls.take(), none, "it was for the check that ended");

    // Nor is anything else done at the rate of the keyboard.
    window.set_dialog(DialogKind::None);
    settle();
    show_ai(&window, &ai_state(Service::Claude, false), Lang::Ko);
    for (key, does) in [(" ".into(), "switch 0"), (enter.clone(), "page 0")] {
        let text: SharedString = key;
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        hold(&text);
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        assert_eq!(calls.take(), [does]);
        press(&window, Key::Tab);
        press(&window, Key::Tab);
        settle();
    }
}

/// The field of the key: dots on the screen and for a screen reader, 저장 off while there is nothing in it or
/// a syllable is composed in it, and empty before the key is given away.
#[test]
fn the_field_of_a_key_gives_it_away_once() {
    let (window, calls) = ai_window();
    let words = Localizer::new(Lang::Ko);
    show_ai(&window, &ai_state(Service::Claude, false), Lang::Ko);
    let save = || ai_stop(&window, &words, 7).accessible_enabled() == Some(true);
    let value = || {
        ai_stop(&window, &words, 5)
            .accessible_value()
            .unwrap_or_default()
    };
    assert!(!save());
    for _ in 0..5 {
        press(&window, Key::Tab);
        settle();
    }
    press(&window, Key::Return);
    assert_eq!(
        calls.take(),
        Vec::<String>::new(),
        "there is nothing to give"
    );

    compose(&window, "ㅎ");
    settle();
    assert!(!save());
    // Neither Enter nor Tab takes the syllable away from the input method.
    press(&window, Key::Return);
    press(&window, Key::Tab);
    settle();
    assert_eq!(calls.take(), Vec::<String>::new());
    commit_composition(&window, "하");
    settle();
    assert!(save());
    chord(&window, &["k"]);
    settle();
    assert_eq!(value(), "●●●●●●");
    let shown: Vec<_> = ElementQuery::from_root(&window)
        .match_inherits("AiDialog")
        .find_first()
        .expect("the window of AI")
        .query_descendants()
        .find_all()
        .iter()
        .flat_map(|part| [part.accessible_label(), part.accessible_value()])
        .flatten()
        .collect();
    assert!(shown.iter().all(|text| !text.contains("하k")), "{shown:?}");

    press(&window, Key::Return);
    settle();
    assert_eq!(calls.take(), ["key 하k"]);
    assert_eq!(value(), "");
    assert!(!save());
    // What is typed and not given goes with the window, as it goes when it opens again.
    chord(&window, &["k"]);
    window.set_dialog(DialogKind::None);
    settle();
    window.set_dialog(DialogKind::Ai);
    settle();
    assert_eq!(value(), "");
}

/// While AI is off only the switch, 닫기 and the way out of a key answer.
#[test]
fn the_settings_of_ai_are_off_but_for_a_key_that_is_kept() {
    let (window, calls) = ai_window();
    let words = Localizer::new(Lang::Ko);
    let mut state = ai_state(Service::ChatGpt, true);
    let _ = state.ai_switched();
    show_ai(&window, &state, Lang::Ko);
    let view = window.get_ai_view();
    assert_eq!(view.stops.iter().collect::<Vec<_>>(), [0, 10, 16]);
    let kept = words.text("ai-key-kept-off", &[]);
    assert_eq!(view.switch_note, kept);
    for (stop, is_on) in [
        (0, true),
        (8, false),
        (9, false),
        (10, true),
        (14, true),
        (16, true),
    ] {
        let place = ai_stop(&window, &words, stop);
        assert_eq!(place.accessible_enabled().unwrap_or(true), is_on, "{stop}");
    }
    let click = |label: &str, role| {
        for part in labelled(&window, label, role) {
            part.invoke_accessible_default_action();
        }
        settle();
        calls.take()
    };
    let company = click("Claude", AccessibleRole::RadioButton);
    assert_eq!(company, Vec::<String>::new());
    let add = words.text("ai-never-add", &[]);
    assert_eq!(click(&add, AccessibleRole::Button), Vec::<String>::new());
    let forget = words.text("ai-key-forget", &[]);
    assert_eq!(click(&forget, AccessibleRole::Button), ["forget 0"]);
}

/// The password of a document is for this once: the window has no 앱을 끝낼 때까지 기억, and Tab passes by
/// where it is otherwise.
#[test]
fn the_password_of_a_document_is_not_kept() {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_password_given(move |text, keep| record.note(format!("{text} {keep}")));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_password_view(PasswordView {
        serial: 1,
        message: "문서".into(),
        once: true,
        ..PasswordView::default()
    });
    window.set_dialog(DialogKind::Password);
    slint::platform::update_timers_and_animations();
    let there = |text: &str| {
        ElementHandle::find_by_accessible_label(&window, text)
            .next()
            .is_some()
    };
    assert!(there("암호 표시") && !there("앱을 끝낼 때까지 기억"));
    chord(&window, &["a"]);
    // 암호 표시, then 취소.
    for _ in 0..2 {
        press(&window, Key::Tab);
        slint::platform::update_timers_and_animations();
    }
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);
    press(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["a false"]);
}

/// The window that makes an archive as Rust shows it when it opens for `사진`.
fn pack_view() -> PackView {
    let formats = ["ZIP", "7z", "TAR", "TAR.GZ", "TAR.XZ", "TAR.ZST"].map(SharedString::from);
    PackView {
        serial: 1,
        items: "사진".into(),
        texts: ModelRc::from(["사진", "", "", ""].map(SharedString::from)),
        wrong: ModelRc::from([false; 4]),
        ending: ".zip".into(),
        folder: "/home".into(),
        formats: ModelRc::from(formats),
        strength: 2,
        takes_password: true,
        ok_enabled: true,
        ..PackView::default()
    }
}

/// A window that shows `view` in the window that makes an archive and notes each of its calls.
fn pack_window(view: PackView) -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_pack_edited(move |field, text| record.note(format!("{field}: {text}")));
    let record = calls.clone();
    window.on_pack_chosen(move |name, value| record.note(format!("{name} {value}")));
    let record = calls.clone();
    window.on_pack_elsewhere(move || record.note("elsewhere"));
    let record = calls.clone();
    window.on_pack_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_pack_view(view);
    window.set_dialog(DialogKind::Pack);
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// The window that makes an archive (ARC-03) by the keys alone: Tab goes round its stops in the
/// order they show, and each does what it says.
#[test]
fn the_pack_window_is_filled_by_the_keys() {
    let (window, calls) = pack_window(PackView {
        format: 1,
        hides_names: true,
        own_piece: true,
        split: 6,
        ..pack_view()
    });
    let tab = || {
        press(&window, Key::Tab);
        slint::platform::update_timers_and_animations();
    };
    // The name has the keys, all selected: what is typed replaces it.
    chord(&window, &["a"]);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["0: a", "accepted"]);
    tab();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["elsewhere"]);
    for part in ["format", "strength"] {
        tab();
        press(&window, Key::RightArrow);
        press(&window, Key::LeftArrow);
        let at = if part == "format" { 1 } else { 2 };
        let steps = [at + 1, at - 1].map(|step| format!("{part} {step}"));
        assert_eq!(calls.take(), steps);
    }
    for field in [1, 2] {
        tab();
        chord(&window, &["b"]);
        assert_eq!(calls.take(), [format!("{field}: b")]);
    }
    for name in ["shown", "names"] {
        tab();
        chord(&window, &[" "]);
        assert_eq!(calls.take(), [format!("{name} 1")]);
    }
    tab();
    press(&window, Key::RightArrow);
    press(&window, Key::LeftArrow);
    assert_eq!(calls.take(), ["split 6", "split 5"]);
    tab();
    chord(&window, &["7"]);
    assert_eq!(calls.take(), ["3: 7"]);
    for call in ["cancelled", "accepted"] {
        tab();
        press(&window, Key::Return);
        assert_eq!(calls.take(), [call]);
    }
    // Round to the name; Esc closes.
    tab();
    chord(&window, &["c"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["0: c", "cancelled"]);
}

/// A TAR has no strength and no password: a line says so where the choices are otherwise, and the
/// keys pass by.
#[test]
fn the_pack_window_passes_by_what_the_format_lacks() {
    let why = "TAR는 줄이지 않고 하나로 묶기만 합니다";
    let (window, calls) = pack_window(PackView {
        format: 2,
        ending: ".tar".into(),
        no_strength: why.into(),
        takes_password: false,
        ..pack_view()
    });
    let shown = |text: &str| {
        ElementHandle::find_by_accessible_label(&window, text)
            .next()
            .is_some()
    };
    assert!(!shown("보통"), "no choice of how small");
    assert!(!shown("암호 표시"));
    for _ in 0..3 {
        press(&window, Key::Tab);
        slint::platform::update_timers_and_animations();
    }
    // Past the format come the pieces.
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["split 1"]);
}

/// A password shows as dots, to a screen reader too, until 암호 표시.
#[test]
fn the_pack_window_hides_its_password() {
    let texts = ["사진", "secret", "secret", ""].map(SharedString::from);
    let view = PackView {
        texts: ModelRc::from(texts),
        ..pack_view()
    };
    let (window, _calls) = pack_window(view.clone());
    let said = |label: &str| {
        ElementHandle::find_by_accessible_label(&window, label)
            .find(|field| field.accessible_role() == Some(AccessibleRole::TextInput))
            .and_then(|field| field.accessible_value())
            .map(|value| value.to_string())
    };
    for label in ["암호", "암호 확인"] {
        let value = said(label).expect("a value");
        assert!(!value.contains("secret"), "{label}: {value}");
    }
    window.set_pack_view(PackView {
        shown: true,
        ..view
    });
    slint::platform::update_timers_and_animations();
    for label in ["암호", "암호 확인"] {
        assert_eq!(said(label).as_deref(), Some("secret"), "{label}");
    }
}

/// While something is wrong the window says so, and makes nothing.
#[test]
fn the_pack_window_says_why_it_cannot_pack() {
    let (window, calls) = pack_window(PackView {
        problem: "두 암호가 서로 다릅니다".into(),
        warns: true,
        ok_enabled: false,
        ..pack_view()
    });
    let why = labelled(&window, "두 암호가 서로 다릅니다", AccessibleRole::Text);
    assert_eq!(why.len(), 1);
    press(&window, Key::Return);
    assert_eq!(calls.take(), [""; 0]);
    // 압축하기 is off: Shift+Tab from the name goes to 취소.
    press_shifted(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// The search window as Rust shows it when it opens: nothing in it but the name.
fn search_view() -> SearchView {
    let texts = ["보고", "", "", "", "", "", "", "", ""].map(SharedString::from);
    SearchView {
        serial: 1,
        place: "사진부터 그 아래 폴더까지".into(),
        texts: ModelRc::from(texts),
        wrong: ModelRc::from([false; 9]),
        label_name: "상관없음".into(),
        offer_at: -1,
        ok_enabled: true,
        ..SearchView::default()
    }
}

/// A window that shows `view` in the search window and notes each of its calls.
fn search_window(view: SearchView) -> (MainWindow, Calls) {
    let window = window();
    let calls = Calls::default();
    let record = calls.clone();
    window.on_search_edited(move |field, text| record.note(format!("{field}: {text}")));
    let record = calls.clone();
    window.on_search_chosen(move |name, value| record.note(format!("{name} {value}")));
    let record = calls.clone();
    window.on_search_composed(move |letters, at| record.note(format!("composed {letters} {at}")));
    let record = calls.clone();
    window.on_app_menu_wanted(move |name| {
        record.note(format!("menu {name}"));
        false
    });
    let record = calls.clone();
    window.on_search_cleared(move || record.note("cleared"));
    let record = calls.clone();
    window.on_search_accepted(move || record.note("accepted"));
    let record = calls.clone();
    window.on_dialog_cancelled(move || record.note("cancelled"));
    window.set_search_view(view);
    window.set_dialog(DialogKind::Search);
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// The search window (FIND-02) by the keys alone: Tab goes round its stops in the order they
/// show, and each does what it says.
#[test]
fn the_search_window_is_filled_by_the_keys() {
    fill_the_search_window(true);
}

/// Where files have no attribute 시스템, the keys pass by its place.
#[test]
fn the_search_window_is_filled_by_the_keys_where_files_have_no_system_attribute() {
    fill_the_search_window(false);
}

fn fill_the_search_window(has_system: bool) {
    let (window, calls) = search_window(SearchView {
        has_system,
        ..search_view()
    });
    let settle = slint::platform::update_timers_and_animations;
    let tab = || {
        press(&window, Key::Tab);
        settle();
    };
    // The name has the keys, all selected: what is typed replaces it.
    chord(&window, &["a"]);
    assert_eq!(calls.take(), ["0: a"]);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["accepted"]);
    tab();
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["name-by 1"]);
    tab();
    chord(&window, &["b"]);
    tab();
    chord(&window, &[" "]);
    tab();
    chord(&window, &[" "]);
    assert_eq!(calls.take(), ["1: b", "content-regex 1", "match-case 1"]);
    tab();
    press(&window, Key::LeftArrow);
    press(&window, Key::RightArrow);
    assert_eq!(calls.take(), ["kind 0", "kind 1"]);
    // The label: its menu, or the one beside it.
    tab();
    press(&window, Key::RightArrow);
    press(&window, Key::LeftArrow);
    chord(&window, &[" "]);
    press(&window, Key::DownArrow);
    assert_eq!(
        calls.take(),
        [
            "label 1",
            "label 0",
            "menu search-labels",
            "menu search-labels"
        ]
    );
    tab();
    chord(&window, &["t"]);
    assert_eq!(calls.take(), ["8: t"]);
    tab();
    chord(&window, &["1"]);
    tab();
    chord(&window, &["2"]);
    tab();
    press(&window, Key::RightArrow);
    tab();
    chord(&window, &["3"]);
    tab();
    chord(&window, &["4"]);
    assert_eq!(
        calls.take(),
        ["2: 1", "3: 2", "by-created 1", "4: 3", "5: 4"]
    );
    let attributes: &[&str] = if has_system {
        &["readonly", "hidden", "system"]
    } else {
        &["readonly", "hidden"]
    };
    for name in attributes {
        tab();
        chord(&window, &[" "]);
        assert_eq!(calls.take(), [format!("{name} 1")]);
    }
    tab();
    chord(&window, &["5"]);
    tab();
    chord(&window, &["6"]);
    assert_eq!(calls.take(), ["6: 5", "7: 6"]);
    // Enter presses the button the keys are on; on 찾기, and in a field, it searches.
    for call in ["cleared", "cancelled", "accepted"] {
        tab();
        press(&window, Key::Return);
        assert_eq!(calls.take(), [call]);
    }
    // Round to the name, and back over 찾기.
    tab();
    chord(&window, &["c"]);
    assert_eq!(calls.take(), ["0: c"]);
    press_shifted(&window, Key::Tab);
    settle();
    chord(&window, &[" "]);
    assert_eq!(calls.take(), ["accepted"]);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
}

/// While its fields ask for nothing the search window says why, and searches nothing; new texts
/// (조건 지우기) go to its fields.
#[test]
fn the_search_window_says_why_it_cannot_search_and_takes_new_texts() {
    let mut wrong = [false; 9];
    wrong[2] = true;
    let (window, calls) = search_window(SearchView {
        wrong: ModelRc::from(wrong),
        problem: "크기는 500 KB나 10 MB처럼 적어 주세요".into(),
        warns: true,
        ok_enabled: false,
        ..search_view()
    });
    let why = labelled(
        &window,
        "크기는 500 KB나 10 MB처럼 적어 주세요",
        AccessibleRole::Text,
    );
    assert_eq!(why.len(), 1);
    press(&window, Key::Return);
    let start = || {
        labelled(&window, "찾기", AccessibleRole::Button)
            .pop()
            .expect("찾기")
    };
    start().invoke_accessible_default_action();
    assert_eq!(calls.take(), [] as [String; 0]);
    // Shift+Tab from the name goes past 찾기 to 취소.
    press_shifted(&window, Key::Tab);
    slint::platform::update_timers_and_animations();
    chord(&window, &[" "]);
    assert_eq!(calls.take(), ["cancelled"]);

    let name = || {
        labelled(&window, "이름", AccessibleRole::TextInput)
            .remove(0)
            .accessible_value()
    };
    assert_eq!(name().as_deref(), Some("보고"));
    window.set_search_view(SearchView {
        serial: 2,
        texts: ModelRc::from([""; 9].map(SharedString::from)),
        ok_enabled: false,
        ..search_view()
    });
    slint::platform::update_timers_and_animations();
    assert_eq!(name().as_deref(), Some(""));
    // The name has the keys again.
    chord(&window, &["a"]);
    assert_eq!(calls.take(), ["0: a"]);
}

/// The search window as Rust shows it while `tags` is in the field of the tags and `offers` are offered.
fn view_with_offers(tags: &str, taken: i32, offers: &[&str], at: i32) -> SearchView {
    let offers: Vec<SharedString> = offers.iter().map(|tag| (*tag).into()).collect();
    SearchView {
        tags: tags.into(),
        tags_taken: taken,
        offers: ModelRc::new(slint::VecModel::from(offers)),
        offer_at: at,
        ..search_view()
    }
}

/// Below the field of the tags those in use are offered: the arrows and Enter are about them while they show,
/// and Esc closes them before the window.
#[test]
fn the_search_window_offers_the_tags_in_use() {
    let settle = slint::platform::update_timers_and_animations;
    let (window, calls) = search_window(view_with_offers("", 0, &[], -1));
    let field = || labelled(&window, "태그", AccessibleRole::TextInput).remove(0);
    let offers = || {
        let shows = |tag: &&str| !labelled(&window, tag, AccessibleRole::ListItem).is_empty();
        ["trip", "travel"].into_iter().filter(shows).count()
    };
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    settle();
    // None yet: ↓ asks for them, and Enter searches.
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["offer-down 0", "accepted"]);
    chord(&window, &["t"]);
    window.set_search_view(view_with_offers("t", 0, &["trip", "travel"], -1));
    settle();
    assert_eq!(offers(), 2);
    press(&window, Key::Return);
    assert_eq!(calls.take(), ["8: t", "accepted"], "none is chosen");
    window.set_search_view(view_with_offers("t", 0, &["trip", "travel"], 1));
    settle();
    press(&window, Key::UpArrow);
    press(&window, Key::Return);
    press(&window, Key::Escape);
    assert_eq!(
        calls.take(),
        ["offer-up 0", "offer-take 1", "offer-close 0"]
    );
    // Rust gave it, and the keys go on after it.
    window.set_search_view(view_with_offers("travel", 1, &[], -1));
    settle();
    assert_eq!(field().accessible_value().as_deref(), Some("travel"));
    chord(&window, &[","]);
    assert_eq!(calls.take(), ["8: travel,"]);
    assert_eq!(offers(), 0);
    press(&window, Key::Escape);
    assert_eq!(calls.take(), ["cancelled"]);
    // They are offered at their field alone, and are none any more once the keys are elsewhere.
    window.set_search_view(view_with_offers("travel", 1, &["trip"], -1));
    settle();
    assert_eq!(offers(), 1);
    press(&window, Key::Tab);
    settle();
    assert_eq!(calls.take(), ["offer-close 0"]);
    assert_eq!(offers(), 0);
}

/// The letters that the Korean input method still composes are told, for what is offered by them; the keys are
/// the input method's meanwhile. A tag that is clicked takes the place of the word with them.
#[test]
fn the_search_window_offers_tags_while_hangul_is_composed() {
    let settle = slint::platform::update_timers_and_animations;
    let (window, calls) = search_window(view_with_offers("", 0, &[], -1));
    let field = || labelled(&window, "태그", AccessibleRole::TextInput).remove(0);
    field().mock_single_click(slint::platform::PointerEventButton::Left);
    settle();
    compose(&window, "여");
    settle();
    commit_composition(&window, "여");
    settle();
    compose(&window, "ㅎ");
    settle();
    let at = "여".len();
    assert_eq!(
        calls.take(),
        [
            "composed 여 0".to_owned(),
            "8: 여".to_owned(),
            format!("composed  {at}"),
            format!("composed ㅎ {at}"),
        ]
    );
    window.set_search_view(view_with_offers("여", 0, &["여행", "여름"], 0));
    settle();
    for key in [Key::DownArrow, Key::UpArrow, Key::Return, Key::Tab] {
        press(&window, key);
    }
    assert_eq!(calls.take(), [""; 0], "none of them while it is composed");
    let offer = labelled(&window, "여름", AccessibleRole::ListItem).remove(0);
    offer.mock_single_click(slint::platform::PointerEventButton::Left);
    window.set_search_view(view_with_offers("여름", 1, &[], -1));
    settle();
    let told = calls.take();
    assert_eq!(
        told.first().map(String::as_str),
        Some("offer-take 1"),
        "{told:?}"
    );
    assert!(!told.contains(&"offer-close 0".to_owned()), "{told:?}");
    assert_eq!(field().accessible_value().as_deref(), Some("여름"));
    chord(&window, &["x"]);
    assert_eq!(
        calls.take(),
        ["8: 여름x"],
        "the letters are gone, and the keys are in the field"
    );
}

/// In the flat view by folder (FIND-06) a head tells the way to its folder, and its files stand a
/// step in; the files of the listed folder itself do not.
#[test]
fn the_heads_of_a_list_by_folder_tell_their_ways() {
    let window = window();
    let row = |name: &str, group: i32, way: &str| FileRow {
        name: name.into(),
        group,
        way: way.into(),
        is_dir: group == 1,
        ..FileRow::default()
    };
    let rows = vec![
        row("a.txt", 0, ""),
        row("바다", 1, "여름/바다"),
        row("b.txt", 2, ""),
    ];
    let show = |mode: i32| {
        window.set_left_pane(PaneView {
            rows: ModelRc::from(Rc::new(slint::VecModel::from(rows.clone()))),
            deep: true,
            deep_flat: true,
            deep_by_folder: true,
            mode,
            ..PaneView::default()
        });
        slint::platform::update_timers_and_animations();
    };
    show(0);
    let item = |name: &str| labelled(&window, name, AccessibleRole::ListItem);
    assert_eq!(item("a.txt").len(), 1);
    assert_eq!(item("여름/바다").len(), 1);
    assert_eq!(item("바다").len(), 0);
    let left_of = |name: &str, text: &str| {
        let item = item(name).remove(0);
        let (top, _, _, bottom) = edges(&item);
        let texts = ElementHandle::find_by_element_type_name(&window, "Text")
            .filter(|each| each.accessible_label().as_deref() == Some(text))
            .filter(|each| {
                let (each_top, _, _, each_bottom) = edges(each);
                each_top >= top - 0.5 && each_bottom <= bottom + 0.5
            })
            .map(|each| edges(&each).1)
            .collect::<Vec<f32>>();
        *texts.last().expect("its text")
    };
    let first = left_of("a.txt", "a.txt");
    assert!((left_of("여름/바다", "여름/바다") - first).abs() < 0.5);
    assert!(left_of("b.txt", "b.txt") > first + 10.0);
    // In the views of icons too, small and large, beside the name and under it.
    for mode in 1..=7 {
        show(mode);
        assert_eq!(item("여름/바다").len(), 1, "mode {mode}");
        assert_eq!(item("바다").len(), 0, "mode {mode}");
        let shown = ElementHandle::find_by_element_type_name(&window, "FolderText")
            .filter(|each| each.size().width > 0.0)
            .count();
        assert_eq!(shown, 1, "mode {mode}");
    }
}

/// The way to the folder of a head has the whole row: at the usual size of the window the column of
/// the names is too narrow for folders to be told apart by it. Nothing else shows there.
#[test]
fn a_head_has_the_whole_row_for_its_way() {
    let window = window();
    window.window().set_size(LogicalSize::new(1280.0, 720.0));
    let way = "2025-06 제주도 여행/원본";
    let row = |name: &str, group: i32| FileRow {
        name: name.into(),
        group,
        way: if group == 1 { way.into() } else { "".into() },
        is_dir: group == 1,
        modified: "2026-12-24 10:00".into(),
        ..FileRow::default()
    };
    let models = PaneModels::default();
    let (pane, _) = Pane::new(
        VPath::local(std::env::temp_dir()).unwrap(),
        VisibilityFilter::default(),
    );
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::new(slint::VecModel::from(vec![
            row("원본", 1),
            row("IMG_0001.jpg", 2),
        ]))),
        deep: true,
        deep_flat: true,
        deep_by_folder: true,
        ..models.view(&pane, true)
    });
    let item = labelled(&window, way, AccessibleRole::ListItem).remove(0);
    let (_, item_left, item_right, _) = edges(&item);
    let shown = ElementHandle::find_by_element_type_name(&window, "FolderText")
        .find(|each| each.size().width > 0.0)
        .expect("the head's way");
    let (_, left, right, _) = edges(&shown);
    let list = (item_right - item_left).min(window.window().size().to_logical(1.0).width);
    assert!(right - left > list * 0.7, "{left} to {right} of {list}");
    // The date is that of the file alone.
    let dates = ElementHandle::find_by_element_type_name(&window, "Text")
        .filter(|each| each.accessible_label().as_deref() == Some("2026-12-24 10:00"))
        .count();
    assert_eq!(dates, 1);
}

/// The strip above a list of what is below the folder (FIND-04, FIND-06): what it says, its
/// buttons and what each asks, and that the list is under it.
#[test]
fn a_list_of_many_folders_has_a_strip_that_stops_and_closes_it() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let noted = Rc::clone(&calls);
    window.on_view_command(move |side, name| noted.borrow_mut().push(format!("{side} {name}")));
    let rows = Rc::new(slint::VecModel::from(vec![FileRow {
        name: "a.txt".into(),
        ..FileRow::default()
    }]));
    let show = |deep: bool, going: bool, folders: bool| {
        window.set_left_pane(PaneView {
            rows: ModelRc::from(Rc::clone(&rows)),
            deep,
            deep_title: "하위 파일 모아 보기".into(),
            deep_note: "1개 · 폴더 3개 확인 중…".into(),
            deep_going: going,
            deep_flat: true,
            deep_folders: folders,
            ..PaneView::default()
        });
    };
    let row_at = || labelled(&window, "a.txt", AccessibleRole::ListItem)[0].absolute_position();
    show(false, false, false);
    let plain = row_at();
    assert!(labelled(&window, "멈추기", AccessibleRole::Button).is_empty());
    assert!(labelled(&window, "하위 파일 모아 보기", AccessibleRole::Groupbox).is_empty());

    show(true, true, false);
    let strip = labelled(&window, "하위 파일 모아 보기", AccessibleRole::Groupbox).remove(0);
    assert_eq!(
        strip.accessible_description(),
        Some("1개 · 폴더 3개 확인 중…".into())
    );
    assert!((row_at().y - plain.y - strip.size().height).abs() < 0.5);
    for (name, role) in [
        ("멈추기", AccessibleRole::Button),
        ("폴더도 보기", AccessibleRole::Checkbox),
        ("폴더별로 묶기", AccessibleRole::Checkbox),
        ("폴더로 돌아가기", AccessibleRole::Button),
    ] {
        let button = labelled(&window, name, role).remove(0);
        let (at, size) = (button.absolute_position(), button.size());
        assert!(
            at.y >= strip.absolute_position().y
                && at.y + size.height <= strip.absolute_position().y + strip.size().height,
            "{name} is within the strip"
        );
        button.invoke_accessible_default_action();
    }
    assert_eq!(
        calls.borrow_mut().split_off(0),
        [
            "0 deep-stop",
            "0 deep-folders",
            "0 deep-by-folder",
            "0 deep-close"
        ]
    );
    // Read to the end: nothing left to stop. With the folders, the box is checked.
    show(true, false, true);
    assert!(labelled(&window, "멈추기", AccessibleRole::Button).is_empty());
    let folders = labelled(&window, "폴더도 보기", AccessibleRole::Checkbox).remove(0);
    assert_eq!(folders.accessible_checked(), Some(true));
    // By folder the folders show anyway.
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::clone(&rows)),
        deep: true,
        deep_title: "폴더별로 묶은 하위 파일".into(),
        deep_flat: true,
        deep_by_folder: true,
        ..PaneView::default()
    });
    assert!(labelled(&window, "폴더도 보기", AccessibleRole::Checkbox).is_empty());
    let grouped = labelled(&window, "폴더별로 묶기", AccessibleRole::Checkbox).remove(0);
    assert_eq!(grouped.accessible_checked(), Some(true));
    // What a search found has its conditions to change, and no folders to add.
    window.set_left_pane(PaneView {
        rows: ModelRc::from(Rc::clone(&rows)),
        deep: true,
        deep_title: "찾기: 보고".into(),
        deep_search: true,
        ..PaneView::default()
    });
    assert!(labelled(&window, "폴더도 보기", AccessibleRole::Checkbox).is_empty());
    labelled(&window, "조건 바꾸기", AccessibleRole::Button)
        .remove(0)
        .invoke_accessible_default_action();
    assert_eq!(calls.borrow_mut().split_off(0), ["0 deep-change"]);
}

/// Where the words of the two boxes would leave the title or the count no room they are icons,
/// whatever the width of the pane and the size of the text.
#[test]
fn the_boxes_of_the_strip_are_icons_in_a_narrow_pane() {
    let window = window();
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let noted = Rc::clone(&calls);
    window.on_view_command(move |side, name| noted.borrow_mut().push(format!("{side} {name}")));
    window.set_left_pane(PaneView {
        deep: true,
        deep_title: "하위 파일 모아 보기".into(),
        deep_note: "13개".into(),
        deep_flat: true,
        deep_folders: true,
        ..PaneView::default()
    });
    let widths = || {
        ["폴더도 보기", "폴더별로 묶기"].map(|name| {
            let found = labelled(&window, name, AccessibleRole::Checkbox);
            assert_eq!(found.len(), 1, "{name}");
            found[0].size().width
        })
    };
    window.window().set_size(LogicalSize::new(2000.0, 720.0));
    assert!(widths().iter().all(|width| *width > 60.0), "{:?}", widths());
    // They take no more than their words need: the room beside them is the note's, not a box's.
    let boxes = ["폴더도 보기", "폴더별로 묶기"]
        .map(|name| edges(&labelled(&window, name, AccessibleRole::Checkbox)[0]));
    let close = edges(&labelled(&window, "폴더로 돌아가기", AccessibleRole::Button)[0]);
    assert!(
        widths().iter().all(|width| *width < 200.0),
        "{:?}",
        widths()
    );
    assert!(close.1 - boxes[1].2 < 12.0 && boxes[1].1 - boxes[0].2 < 12.0);
    click_at(
        &window,
        boxes[0].1 - 40.0,
        f32::midpoint(boxes[0].0, boxes[0].3),
    );
    assert_eq!(calls.borrow_mut().split_off(0), [] as [String; 0]);
    // A longer note takes the room of the words.
    let note = |note: &str| {
        let mut view = window.get_left_pane();
        view.deep_note = note.into();
        window.set_left_pane(view);
    };
    // Long in any font: that of the system may be a narrow one.
    let long =
        "95,190개 · 폴더까지 세어 200,000개까지만 보여 줍니다 · 읽지 못한 폴더 12개 · ".repeat(4);
    note(&long);
    assert_eq!(widths(), [28.0, 28.0]);
    // In a pane too narrow for the title the count at the start of the note still shows.
    window.window().set_size(LogicalSize::new(900.0, 720.0));
    let count = ElementHandle::find_by_element_id(&window, "DeepStrip::note-text")
        .next()
        .expect("the note");
    assert!(count.size().width >= 72.0, "{:?}", count.size());
    window.window().set_size(LogicalSize::new(2000.0, 720.0));
    note("13개");
    assert!(widths().iter().all(|width| *width > 60.0), "{:?}", widths());

    // So does a long title, or the same one in a narrower pane.
    let mut view = window.get_left_pane();
    view.deep_title = "찾기: 회의록 보고서 ".repeat(4).into();
    window.set_left_pane(view);
    window.window().set_size(LogicalSize::new(1000.0, 720.0));
    assert_eq!(widths(), [28.0, 28.0]);
    let folders = labelled(&window, "폴더도 보기", AccessibleRole::Checkbox).remove(0);
    let grouped = labelled(&window, "폴더별로 묶기", AccessibleRole::Checkbox).remove(0);
    assert_eq!(folders.accessible_checked(), Some(true));
    assert_eq!(grouped.accessible_checked(), Some(false));
    assert!(folders.absolute_position().x + 28.0 <= grouped.absolute_position().x);
    folders.invoke_accessible_default_action();
    grouped.invoke_accessible_default_action();
    assert_eq!(
        calls.borrow_mut().split_off(0),
        ["0 deep-folders", "0 deep-by-folder"]
    );
}

/// The photo viewer's window with a photo of several, 400 by 300 in its middle, on the testing
/// backend, and what it asks for: its buttons, keys, wheel and drags.
fn photo_window() -> (PhotoWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_photo_window().expect("PhotoWindow builds");
    window.window().set_size(LogicalSize::new(1000.0, 720.0));
    window.set_keys(ui_bridge::photo_keys(Os::Windows));
    window.set_name("바다.jpg".into());
    window.set_place("2 / 9".into());
    window.set_zoom("50%".into());
    window.set_shown(true);
    window.set_several(true);
    window.set_fits(true);
    window.set_moves(true);
    window.set_photo_x(300.0);
    window.set_photo_y(180.0);
    window.set_photo_width(400.0);
    window.set_photo_height(300.0);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_key(move |text, ctrl, _, _, _| {
        record.note(format!("key {text} {ctrl}"));
        true
    });
    let record = calls.clone();
    window.on_wheel(move |x, y, delta| record.note(format!("wheel {x} {y} {delta}")));
    let record = calls.clone();
    window.on_dragged(move |x, y| record.note(format!("dragged {x} {y}")));
    window.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// The buttons of `window` with their names, in the order of the screen.
fn photo_buttons(window: &PhotoWindow) -> Vec<(ElementHandle, String)> {
    let mut buttons: Vec<_> = window
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Button)
        .find_all()
        .into_iter()
        .map(|button| {
            let name = button.accessible_label().unwrap_or_default().to_string();
            (button, name)
        })
        .collect();
    buttons.sort_by(|a, b| {
        let x = |button: &ElementHandle| button.absolute_position().x;
        x(&a.0).total_cmp(&x(&b.0))
    });
    buttons
}

#[test]
fn every_button_has_a_name_for_a_screen_reader() {
    let (window, calls) = photo_window();
    let expected = [
        ("이전 사진", PhotoAct::Previous),
        ("다음 사진", PhotoAct::Next),
        ("축소", PhotoAct::Smaller),
        ("확대", PhotoAct::Larger),
        ("실제 크기", PhotoAct::Actual),
        ("왼쪽으로 돌리기", PhotoAct::TurnLeft),
        ("오른쪽으로 돌리기", PhotoAct::TurnRight),
        ("슬라이드쇼", PhotoAct::Slideshow),
        ("사진 정보", PhotoAct::Facts),
        ("전체 화면", PhotoAct::FullScreen),
    ];
    let buttons = photo_buttons(&window);
    let names: Vec<&str> = buttons.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(names, expected.map(|(name, _)| name));
    for ((button, name), (_, act)) in buttons.iter().zip(expected) {
        assert!(
            button.accessible_description().is_some(),
            "{name} has a key"
        );
        button.invoke_accessible_default_action();
        assert_eq!(calls.take(), [format!("{act:?}")], "{name}");
    }
    // The photo is an image with its file's name.
    let photo = ElementHandle::find_by_accessible_label(&window, "바다.jpg")
        .find(|element| element.accessible_role() == Some(AccessibleRole::Image));
    assert!(photo.is_some());
    // The ones with two states say what they do now; those with nothing to do are off.
    window.set_fits(false);
    window.set_slideshow(true);
    window.set_fills_screen(true);
    window.set_several(false);
    slint::platform::update_timers_and_animations();
    let buttons = photo_buttons(&window);
    let names: Vec<&str> = buttons.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(names[4], "창에 맞추기");
    assert_eq!(names[7], "슬라이드쇼 멈추기");
    assert_eq!(names[9], "전체 화면 끝내기");
    for off in [0, 1, 7] {
        assert_eq!(buttons[off].0.accessible_enabled(), Some(false));
    }
}

#[test]
fn the_buttons_leave_the_full_screen_to_the_photo() {
    let (window, calls) = photo_window();
    let wait =
        |ms| i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(ms));
    let pointer = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        let moved = WindowEvent::PointerMoved { position };
        window.window().dispatch_event(moved);
        slint::platform::update_timers_and_animations();
    };
    let shown = || !photo_buttons(&window).is_empty();
    // In a window they stay, and the photo has the room above them.
    wait(5000);
    assert!(shown());
    assert_eq!(window.get_room_width(), 1000.0);
    assert!(window.get_room_height() < 720.0);
    window.set_fills_screen(true);
    slint::platform::update_timers_and_animations();
    assert_eq!(window.get_room_height(), 720.0);
    wait(1500);
    assert!(shown());
    wait(1000);
    assert!(!shown());
    // A move of the pointer brings them back, for as long as it is on them.
    pointer(500.0, 300.0);
    assert!(shown());
    pointer(500.0, 700.0);
    wait(5000);
    assert!(shown());
    pointer(500.0, 300.0);
    wait(2500);
    assert!(!shown());
    // The wheel zooms at the pointer, a drag moves the photo, and a key is the viewer's.
    calls.take();
    let position = LogicalPosition::new(500.0, 300.0);
    let window = window.window();
    window.dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y: 60.0,
    });
    assert_eq!(calls.take(), ["wheel 500 300 60"]);
    let button = slint::platform::PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    let position = LogicalPosition::new(510.0, 280.0);
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(calls.take(), ["dragged 10 -20"]);
    window.dispatch_event(WindowEvent::KeyPressed { text: "r".into() });
    assert_eq!(calls.take(), ["key r false"]);
}

/// The text viewer's window with two lines of a text, on the testing backend, and what it asks for.
fn text_window() -> (TextWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_text_window().expect("TextWindow builds");
    window.window().set_size(LogicalSize::new(1000.0, 720.0));
    window.set_keys(ui_bridge::text_keys(Os::Windows));
    window.set_name("메모.txt".into());
    window.set_facts("2줄".into());
    window.set_encoding("UTF-8".into());
    let encodings = ["자동 (UTF-8)", "UTF-8", "한국어 (CP949)"].map(SharedString::from);
    window.set_encodings(ModelRc::from(encodings));
    window.set_zoom("100%".into());
    window.set_shown(true);
    window.set_line_height(20.0);
    window.set_digits_width(30.0);
    let line = |number: &str, text: &str| TextLineView {
        number: number.into(),
        text: text.into(),
        ..TextLineView::default()
    };
    window.set_lines(ModelRc::from([line("1", "하나"), line("", "둘")]));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_key(move |text, ctrl, shift, _, _, in_field| {
        record.note(format!("key {text} {ctrl} {shift} {in_field}"));
        // As the app: what a field needs is left to it.
        !in_field || ctrl
    });
    let record = calls.clone();
    window.on_wheel(move |x, y| record.note(format!("wheel {x} {y}")));
    let record = calls.clone();
    window.on_pressed(move |x, y, more| record.note(format!("pressed {x} {y} {more}")));
    let record = calls.clone();
    window.on_dragged(move |x, y| record.note(format!("dragged {x} {y}")));
    let record = calls.clone();
    window.on_bar_moved(move |at| record.note(format!("bar {at:.2}")));
    let record = calls.clone();
    window.on_find_changed(move |text, regex, exact| {
        record.note(format!("find {text} {regex} {exact}"));
    });
    let record = calls.clone();
    window.on_line_chosen(move |text| record.note(format!("line {text}")));
    let record = calls.clone();
    window.on_encoding_picked(move |index| record.note(format!("encoding {index}")));
    window.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    (window, calls)
}

/// The buttons of a viewer that show, with their names, in the order of the screen: those of the
/// search before those at its foot.
fn buttons_in_order(window: &impl ElementRoot) -> Vec<(ElementHandle, String)> {
    let mut buttons: Vec<_> = [AccessibleRole::Button, AccessibleRole::Checkbox]
        .into_iter()
        .flat_map(|role| {
            let root = window.root_element();
            root.query_descendants()
                .match_accessible_role(role)
                .find_all()
        })
        .map(|button| {
            let name = button.accessible_label().unwrap_or_default().to_string();
            (button, name)
        })
        .collect();
    buttons.sort_by(|a, b| {
        let at = |button: &ElementHandle| {
            let at = button.absolute_position();
            ((at.y / 40.0).round(), at.x)
        };
        let (a, b) = (at(&a.0), at(&b.0));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    buttons
}

#[test]
fn every_button_of_the_text_viewer_has_a_name() {
    let (window, calls) = text_window();
    let at_the_foot = [
        ("인코딩: UTF-8", ""),
        ("찾기", "Find"),
        ("자동 줄 바꿈", "Wrap"),
        ("글자 작게", "Smaller"),
        ("글자 크게", "Larger"),
        ("전체 화면", "FullScreen"),
    ];
    let check = |buttons: &[(ElementHandle, String)], expected: &[(&str, &str)]| {
        let names: Vec<&str> = buttons.iter().map(|(_, name)| name.as_str()).collect();
        let named: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, named);
        for ((button, name), (_, does)) in buttons.iter().zip(expected) {
            if !does.is_empty() {
                button.invoke_accessible_default_action();
                assert_eq!(calls.take(), [*does], "{name}");
            }
        }
    };
    let buttons = buttons_in_order(&window);
    check(&buttons, &at_the_foot);
    assert!(buttons.iter().all(|(button, _)| {
        button
            .accessible_description()
            .is_some_and(|key| !key.is_empty())
    }));
    // The search has its own, over those.
    window.set_finds(true);
    window.set_find_text("바늘".into());
    slint::platform::update_timers_and_animations();
    let buttons = buttons_in_order(&window);
    check(
        &buttons[..5],
        &[
            ("대소문자 구분", "find 바늘 false true"),
            ("정규식", "find 바늘 true false"),
            ("이전 찾기", "FindPrevious"),
            ("다음 찾기", "FindNext"),
            ("닫기", "CloseBar"),
        ],
    );
    // A line says its number and its text.
    for name in ["1: 하나", "둘"] {
        let line = ElementHandle::find_by_accessible_label(&window, name).next();
        assert!(line.is_some(), "{name}");
    }
}

#[test]
fn the_text_viewer_tells_of_the_pointer_and_the_keys() {
    let (window, calls) = text_window();
    let numbers = window.get_number_width();
    let own = window.window();
    let button = slint::platform::PointerEventButton::Left;
    // In the text's own places, right of the numbers.
    let position = LogicalPosition::new(numbers + 25.0, 30.0);
    own.dispatch_event(WindowEvent::PointerPressed { position, button });
    let position = LogicalPosition::new(numbers + 45.0, 50.0);
    own.dispatch_event(WindowEvent::PointerMoved { position });
    own.dispatch_event(WindowEvent::PointerReleased { position, button });
    assert_eq!(calls.take(), ["pressed 25 30 false", "dragged 45 50"]);
    own.dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y: -60.0,
    });
    assert_eq!(calls.take(), ["wheel 0 -60"]);
    // With Ctrl it changes the size of the text, by a step for each notch.
    own.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    for delta_y in [30.0, 30.0, -60.0] {
        own.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y,
        });
    }
    own.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    let sizes: Vec<_> = calls
        .take()
        .into_iter()
        .filter(|call| !call.starts_with("key"))
        .collect();
    assert_eq!(sizes, ["Larger", "Smaller"]);
    let press = |text: &str| {
        own.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        own.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
    };
    press("a");
    assert_eq!(calls.take(), ["key a false false false"]);
    // In the search the letters are what is looked for, and Enter goes to the next place.
    window.set_finds(true);
    window.invoke_focus_find();
    slint::platform::update_timers_and_animations();
    press("a");
    assert_eq!(
        calls.take(),
        ["key a false false true", "find a false false"]
    );
    press("\n");
    assert_eq!(calls.take(), ["key \n false false true", "FindNext"]);
    window.set_finds(false);
    window.set_asks_line(true);
    window.invoke_focus_line();
    slint::platform::update_timers_and_animations();
    press("7");
    press("\n");
    let line = calls.take().pop();
    assert_eq!(line.as_deref(), Some("line 7"));
    // With Shift too, which goes back in a search: there is none here.
    own.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Shift.into(),
    });
    calls.take();
    press("\n");
    assert_eq!(calls.take(), ["line 7"]);
}

#[test]
fn only_the_left_button_picks_in_the_text_viewer() {
    let (window, calls) = text_window();
    let numbers = window.get_number_width();
    let own = window.window();
    let [left, right] = [
        slint::platform::PointerEventButton::Left,
        slint::platform::PointerEventButton::Right,
    ];
    let press = |x: f32, y: f32, button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerPressed { position, button });
    };
    let go = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerMoved { position });
    };
    let release = |x: f32, y: f32, button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    press(numbers + 25.0, 30.0, right);
    go(numbers + 45.0, 50.0);
    // Held outside of the text, where it would go on by itself.
    go(numbers + 45.0, -50.0);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(500));
    release(numbers + 45.0, 50.0, right);
    assert_eq!(calls.take(), [""; 0]);
    // A drag to the edge of the screen goes on past it where the window has no room beside it.
    press(numbers + 25.0, 30.0, left);
    go(numbers + 25.0, 0.0);
    window.set_fills_screen(true);
    go(numbers + 26.0, 0.0);
    release(numbers + 26.0, 0.0, left);
    go(numbers + 60.0, 60.0);
    let expected = ["pressed 25 30 false", "dragged 25 0", "dragged 26 -1"];
    assert_eq!(calls.take(), expected);
}

#[test]
fn the_bar_of_the_text_viewer_is_dragged_by_its_thumb() {
    let (window, calls) = text_window();
    window.set_bar_at(0.5);
    window.set_bar_shows(0.1);
    slint::platform::update_timers_and_animations();
    let own = window.window();
    let [left, right] = [
        slint::platform::PointerEventButton::Left,
        slint::platform::PointerEventButton::Right,
    ];
    let x = window.get_number_width() + window.get_room_width() + 7.0;
    let height = window.get_room_height();
    let (middle, free) = (height / 2.0, 0.9 * height);
    let press = |y: f32, button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerPressed { position, button });
    };
    let go = |y: f32| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerMoved { position });
    };
    let release = |y: f32, button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerReleased { position, button });
    };
    // Taking the thumb moves nothing: the screen would jump by a rounding.
    press(middle + 5.0, left);
    release(middle + 5.0, left);
    assert_eq!(calls.take(), [""; 0]);
    press(middle + 5.0, left);
    go(middle + 5.0 + 0.25 * free);
    release(middle + 5.0 + 0.25 * free, left);
    go(middle);
    assert_eq!(calls.take(), ["bar 0.75"]);
    // Beside it the thumb comes there.
    press(0.05 * height + 0.1 * free, left);
    release(0.05 * height + 0.1 * free, left);
    assert_eq!(calls.take(), ["bar 0.10"]);
    press(middle, right);
    go(middle + 50.0);
    release(middle + 50.0, right);
    assert_eq!(calls.take(), [""; 0]);
}

/// In the narrowest window with the largest text, each button is there and clear of the next, with
/// the longest there is to say beside them.
#[test]
fn the_buttons_of_the_text_viewer_fit_in_a_narrow_window() {
    let (window, _) = text_window();
    window.set_name("아주 긴 이름의 서버 기록, 2026년 12월 셋째 주.log".into());
    window.set_facts("11,734,749줄 넘음, 세는 중…".into());
    window.set_encoding("서유럽어 (Windows-1252)".into());
    window.set_zoom("300%".into());
    window.set_finds(true);
    window.set_tally("1,234,567개, 찾는 중…".into());
    for scale in [100, 130] {
        window.set_font_scale(scale);
        for width in [640.0, 1000.0] {
            window.window().set_size(LogicalSize::new(width, 480.0));
            slint::platform::update_timers_and_animations();
            let buttons = buttons_in_order(&window);
            assert_eq!(buttons.len(), 11);
            for row in [&buttons[..5], &buttons[5..]] {
                let mut end = 0.0;
                for (button, name) in row {
                    let from = button.absolute_position().x;
                    assert!(from >= end, "{scale} {width} {name}: {from} {end}");
                    end = from + button.size().width;
                }
                assert!(end <= width, "{scale} {width}: {end}");
            }
        }
    }
}

/// The PDF viewer's window with two pages of a document, on the testing backend, and what it asks
/// for.
fn pdf_window() -> (PdfWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_pdf_window().expect("PdfWindow builds");
    window.window().set_size(LogicalSize::new(1000.0, 720.0));
    window.set_keys(ui_bridge::pdf_keys(Os::Windows));
    window.set_prints(true);
    window.set_name("보고서.pdf".into());
    window.set_document_title("분기 보고".into());
    window.set_place("1 / 2".into());
    window.set_zoom("100%".into());
    window.set_has_picked(true);
    window.set_shown(true);
    let page = |name: &str, words: &str, y: f32| PdfPageView {
        name: name.into(),
        words: words.into(),
        area: PdfArea {
            x: 12.0,
            y,
            width: 600.0,
            height: 300.0,
        },
        ..PdfPageView::default()
    };
    window.set_pictures(ModelRc::from([
        PdfPicture::default(),
        PdfPicture::default(),
    ]));
    window.set_pages(ModelRc::from([
        page("1쪽", "첫 쪽의 글", 12.0),
        page("2쪽", "", 324.0),
    ]));
    let heading = |title: &str, level: i32| PdfHeadingView {
        title: title.into(),
        level,
        leads: true,
    };
    window.set_headings(ModelRc::from([heading("1장", 0), heading("1절", 1)]));
    let small = |number: &str| PdfSmallView {
        number: number.into(),
        picture: slint::Image::default(),
        width: 100.0,
        height: 140.0,
    };
    window.set_small_pages(ModelRc::from([small("1쪽"), small("2쪽")]));
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_key(move |text, ctrl, shift, _, _, in_field| {
        record.note(format!("key {text} {ctrl} {shift} {in_field}"));
        // As the app: what a field needs is left to it, and Tab goes on.
        (!in_field || ctrl) && !text.starts_with(char::from(Key::Tab))
    });
    let record = calls.clone();
    window.on_wheel(move |x, y| record.note(format!("wheel {x} {y}")));
    let record = calls.clone();
    window.on_wheel_zoom(move |delta, x, y| record.note(format!("zoom {delta} {x} {y}")));
    let record = calls.clone();
    window.on_hovered(move |x, y| record.note(format!("hovered {x} {y}")));
    let record = calls.clone();
    window.on_pressed(move |x, y, more| record.note(format!("pressed {x} {y} {more}")));
    let record = calls.clone();
    window.on_dragged(move |x, y| record.note(format!("dragged {x} {y}")));
    let record = calls.clone();
    window.on_released(move |x, y| record.note(format!("released {x} {y}")));
    let record = calls.clone();
    window.on_find_changed(move |text, regex, exact| {
        record.note(format!("find {text} {regex} {exact}"));
    });
    let record = calls.clone();
    window.on_page_chosen(move |text| record.note(format!("page {text}")));
    let record = calls.clone();
    window.on_password_given(move |text| record.note(format!("password {text}")));
    let record = calls.clone();
    window.on_side_chosen(move |outline| record.note(format!("outline {outline}")));
    let record = calls.clone();
    window.on_heading_picked(move |index| record.note(format!("heading {index}")));
    let record = calls.clone();
    window.on_page_picked(move |index| record.note(format!("small {index}")));
    let record = calls.clone();
    window.on_note_seen(move || record.note("seen".to_owned()));
    let record = calls.clone();
    window.on_printing_stopped(move || record.note("stopped".to_owned()));
    window.show().expect("the window shows");
    slint::platform::update_timers_and_animations();
    calls.take();
    (window, calls)
}

/// What is said over the pages goes with its button, which stops the printing while that goes on.
#[test]
fn the_note_of_the_pdf_viewer_stops_the_printing() {
    let (window, calls) = pdf_window();
    let press = |label: &str| {
        let buttons = buttons_in_order(&window);
        let button = buttons.iter().find(|(_, name)| name == label);
        let (button, _) = button.unwrap_or_else(|| panic!("no button {label}"));
        button.invoke_accessible_default_action();
        calls.take()
    };
    window.set_note("인쇄하는 중… 2 / 3쪽".into());
    window.set_note_stops(true);
    assert_eq!(press("취소"), ["stopped"]);
    window.set_note_stops(false);
    assert_eq!(press("닫기"), ["seen"]);
    // A system without a way to print has no button for it.
    window.set_prints(false);
    let buttons = buttons_in_order(&window);
    assert!(buttons.iter().all(|(_, name)| name != "인쇄…"));
}

#[test]
fn every_button_of_the_pdf_viewer_has_a_name() {
    let (window, calls) = pdf_window();
    let check = |buttons: &[(ElementHandle, String)], expected: &[(&str, &str)]| {
        let names: Vec<&str> = buttons.iter().map(|(_, name)| name.as_str()).collect();
        let named: Vec<&str> = expected.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, named);
        for ((button, name), (_, does)) in buttons.iter().zip(expected) {
            button.invoke_accessible_default_action();
            assert_eq!(calls.take(), [*does], "{name}");
        }
    };
    let buttons = buttons_in_order(&window);
    check(
        &buttons,
        &[
            ("옆 막대", "Side"),
            ("쪽 번호: 1 / 2", "GoToPage"),
            ("찾기", "Find"),
            ("복사", "Copy"),
            ("인쇄…", "Print"),
            ("축소", "Smaller"),
            ("확대", "Larger"),
            ("너비에 맞추기", "FitWidth"),
            ("쪽에 맞추기", "FitPage"),
            ("두 쪽씩 보기", "Pairs"),
            ("전체 화면", "FullScreen"),
        ],
    );
    assert!(buttons.iter().all(|(button, _)| {
        button
            .accessible_description()
            .is_some_and(|key| !key.is_empty())
    }));
    // The search has its own over those, and the list at the side at its top.
    window.set_finds(true);
    window.set_find_text("바늘".into());
    window.set_side_shows(true);
    window.set_side_outline(true);
    slint::platform::update_timers_and_animations();
    calls.take();
    let buttons = buttons_in_order(&window);
    check(
        &buttons[..7],
        &[
            ("목차", "outline true"),
            ("쪽", "outline false"),
            ("대소문자 구분", "find 바늘 false true"),
            ("정규식", "find 바늘 true false"),
            ("이전 찾기", "FindPrevious"),
            ("다음 찾기", "FindNext"),
            ("닫기", "CloseBar"),
        ],
    );
    // A page says its number and its words, and the outline its headings.
    for name in ["1쪽: 첫 쪽의 글", "2쪽", "1장", "1절"] {
        let there = ElementHandle::find_by_accessible_label(&window, name).next();
        assert!(there.is_some(), "{name}");
    }
}

#[test]
fn the_pdf_viewer_tells_of_the_pointer_and_the_keys() {
    let (window, calls) = pdf_window();
    let own = window.window();
    let button = slint::platform::PointerEventButton::Left;
    let at = LogicalPosition::new;
    let go = |x: f32, y: f32| {
        let position = at(x, y);
        own.dispatch_event(WindowEvent::PointerMoved { position });
    };
    go(30.0, 40.0);
    assert_eq!(
        calls.take().last().map(String::as_str),
        Some("hovered 30 40")
    );
    let position = at(30.0, 40.0);
    own.dispatch_event(WindowEvent::PointerPressed { position, button });
    go(60.0, 70.0);
    let position = at(60.0, 70.0);
    own.dispatch_event(WindowEvent::PointerReleased { position, button });
    let held = calls.take();
    assert_eq!(held[0], "pressed 30 40 false");
    assert!(held.contains(&"dragged 60 70".to_owned()), "{held:?}");
    assert!(held.contains(&"released 60 70".to_owned()), "{held:?}");
    // Not with the right one.
    let right = slint::platform::PointerEventButton::Right;
    own.dispatch_event(WindowEvent::PointerPressed {
        position,
        button: right,
    });
    own.dispatch_event(WindowEvent::PointerReleased {
        position,
        button: right,
    });
    assert!(!calls.take().iter().any(|call| call.starts_with("pressed")));
    let wheel = |delta_y: f32| {
        own.dispatch_event(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y,
        });
    };
    wheel(-60.0);
    assert_eq!(calls.take()[0], "wheel 0 -60");
    own.dispatch_event(WindowEvent::KeyPressed {
        text: Key::Control.into(),
    });
    calls.take();
    wheel(30.0);
    assert_eq!(calls.take()[0], "zoom 30 60 70");
    own.dispatch_event(WindowEvent::KeyReleased {
        text: Key::Control.into(),
    });
    calls.take();
    let press = |text: &str| {
        own.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        own.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
        slint::platform::update_timers_and_animations();
    };
    press("a");
    assert_eq!(calls.take(), ["key a false false false"]);
    window.set_finds(true);
    window.invoke_focus_find();
    slint::platform::update_timers_and_animations();
    press("a");
    press("\n");
    assert_eq!(
        calls.take(),
        [
            "key a false false true",
            "find a false false",
            "key \n false false true",
            "FindNext"
        ]
    );
    window.set_finds(false);
    window.set_asks_page(true);
    window.invoke_focus_page();
    slint::platform::update_timers_and_animations();
    press("7");
    press("\n");
    assert_eq!(calls.take().last().map(String::as_str), Some("page 7"));
}

#[test]
fn a_locked_pdf_asks_for_its_password() {
    let (window, calls) = pdf_window();
    window.set_shown(false);
    window.set_pages(ModelRc::default());
    window.set_pictures(ModelRc::default());
    window.set_asks_password(true);
    slint::platform::update_timers_and_animations();
    window.invoke_focus_password();
    slint::platform::update_timers_and_animations();
    calls.take();
    let press = |text: &str| {
        let own = window.window();
        own.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
        own.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
        slint::platform::update_timers_and_animations();
    };
    // Nothing is given before something is written.
    press("\n");
    assert_eq!(calls.take(), [""; 0]);
    press("p");
    press("w");
    press("\n");
    assert_eq!(calls.take().last().map(String::as_str), Some("password pw"));
    // It is a field for a password, and says so.
    let field = ElementHandle::find_by_accessible_label(&window, "암호")
        .find(|it| it.accessible_role() == Some(AccessibleRole::TextInput))
        .expect("a field for the password");
    assert!(field.size().width > 100.0);
    // What was written there is not kept.
    window.invoke_focus_pages();
    window.invoke_focus_password();
    slint::platform::update_timers_and_animations();
    calls.take();
    press("\n");
    assert_eq!(calls.take(), [""; 0]);
}

#[test]
fn the_keys_go_through_the_list_at_the_side() {
    let (window, calls) = pdf_window();
    window.set_side_shows(true);
    window.set_side_outline(true);
    window.set_heading(0);
    slint::platform::update_timers_and_animations();
    let press = |text: SharedString| {
        let own = window.window();
        own.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        own.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    };
    press(Key::Tab.into());
    calls.take();
    press(Key::DownArrow.into());
    press(Key::DownArrow.into());
    press("\n".into());
    assert_eq!(calls.take(), ["heading 1"]);
    // The keys it has no use for are the pages'.
    press(Key::PageDown.into());
    let passed = calls.take();
    assert!(
        passed.len() == 1 && passed[0].starts_with("key "),
        "{passed:?}"
    );
    window.set_side_outline(false);
    slint::platform::update_timers_and_animations();
    press(Key::End.into());
    press("\n".into());
    assert_eq!(calls.take(), ["small 1"]);
    // Esc brings them back to the pages, without closing anything.
    press(Key::Escape.into());
    assert_eq!(calls.take(), [""; 0]);
    press(Key::DownArrow.into());
    assert_eq!(calls.take().len(), 1);
}

/// A page that takes long says that it is being drawn, and a note goes by itself after a while.
#[test]
fn the_pdf_viewer_says_what_takes_long() {
    let (window, calls) = pdf_window();
    let wait = |millis: u64| {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(millis));
    };
    let drawing = || ElementHandle::find_by_accessible_label(&window, "쪽을 그리는 중…").count();
    assert_eq!(drawing(), 0);
    wait(1000);
    assert_eq!(drawing(), 2);
    let mut drawn = slint::SharedPixelBuffer::new(4, 4);
    drawn
        .make_mut_slice()
        .fill(slint::Rgba8Pixel::new(1, 2, 3, 255));
    let picture = PdfPicture {
        whole: slint::Image::from_rgba8(drawn),
        part: slint::Image::default(),
    };
    window.get_pictures().set_row_data(0, picture);
    wait(10);
    assert_eq!(drawing(), 1);
    // One that stays until it is seen, and one that passes.
    window.set_note("웹 주소".into());
    wait(4000);
    assert_eq!(calls.take(), [""; 0]);
    window.set_note_passes(true);
    wait(1);
    wait(4000);
    assert_eq!(calls.take(), ["seen"]);
}

/// In the narrowest window with the largest text, each button is there and clear of the next, with
/// the longest there is to say beside them.
#[test]
fn the_buttons_of_the_pdf_viewer_fit_in_a_narrow_window() {
    let (window, _) = pdf_window();
    window.set_name("아주 긴 이름의 사업 계획서, 2026년 12월 셋째 주 고침.pdf".into());
    window.set_document_title("아주 긴 제목의 사업 계획서와 그 부록".into());
    window.set_place("12,345 / 99,999".into());
    window.set_zoom("800%".into());
    window.set_finds(true);
    window.set_tally("1,234,567개, 찾는 중…".into());
    for scale in [100, 130] {
        window.set_font_scale(scale);
        for width in [640.0, 1000.0] {
            window.window().set_size(LogicalSize::new(width, 480.0));
            slint::platform::update_timers_and_animations();
            let buttons = buttons_in_order(&window);
            assert_eq!(buttons.len(), 16);
            for row in [&buttons[..5], &buttons[5..]] {
                let mut end = 0.0;
                for (button, name) in row {
                    let from = button.absolute_position().x;
                    assert!(from >= end, "{scale} {width} {name}: {from} {end}");
                    end = from + button.size().width;
                }
                assert!(end <= width, "{scale} {width}: {end}");
            }
        }
    }
}

/// In the narrowest window with the largest text, each button is there and clear of the next.
#[test]
fn the_buttons_of_the_viewer_fit_in_a_narrow_window() {
    let (window, _) = photo_window();
    window.set_name("아주 긴 이름의 바다 사진, 제주도 여행 셋째 날 오후.jpg".into());
    window.set_place("1234 / 5678".into());
    let settle = slint::platform::update_timers_and_animations;
    for scale in [100, 130] {
        window.set_font_scale(scale);
        for width in [640.0, 1000.0] {
            window.window().set_size(LogicalSize::new(width, 480.0));
            settle();
            let buttons = photo_buttons(&window);
            let mut end = 0.0;
            for (button, name) in &buttons {
                let from = button.absolute_position().x;
                assert!(from >= end, "{scale} {width} {name}: {from} {end}");
                end = from + button.size().width;
            }
            assert!(end <= width, "{scale} {width}: {end}");
            // Those in the middle are there when there is room.
            let first = buttons[0].0.absolute_position().x;
            let last = &buttons[7].0;
            let last = last.absolute_position().x + last.size().width;
            let aside = (first - (width - last)).abs();
            assert!(width < 1000.0 || aside < 2.0, "{scale}: {first} {last}");
        }
    }
}

#[test]
fn the_facts_of_a_photo_move_and_stay_clear_of_the_buttons() {
    let (window, _) = photo_window();
    let facts: Vec<PhotoFact> = (0..30)
        .map(|n| PhotoFact {
            label: format!("이름 {n}").into(),
            value: format!("값 {n}").into(),
        })
        .collect();
    window.set_facts(ModelRc::from(Rc::new(slint::VecModel::from(facts))));
    let settle = slint::platform::update_timers_and_animations;
    let place = |n: usize| {
        let name = format!("이름 {n}: 값 {n}");
        let found = ElementHandle::find_by_accessible_label(&window, &name).next();
        found.map(|fact| (fact.absolute_position().y, fact.size().height))
    };
    settle();
    let names = || {
        let buttons = photo_buttons(&window);
        buttons
            .into_iter()
            .map(|(_, name)| name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names()[8], "사진 정보");
    window.set_shows_facts(true);
    settle();
    assert_eq!(names()[8], "사진 정보 숨기기");
    // One that is in sight before and after.
    let (at, _) = place(5).expect("a fact");
    window.invoke_scroll_facts(false);
    assert_eq!(place(5).expect("it stays").0, at);
    window.invoke_scroll_facts(true);
    assert_eq!(place(5).expect("it moves").0, at - 60.0);
    // To its end, where the last one is above the buttons that lie over the full screen.
    window.set_fills_screen(true);
    for _ in 0..40 {
        window.invoke_scroll_facts(true);
    }
    settle();
    let (last, height) = place(29).expect("the last fact");
    let bar = photo_buttons(&window)[0].0.absolute_position().y;
    assert!(last > 0.0 && last + height <= bar, "{last} {height} {bar}");
    // The facts of the photo before go when the next one takes long to read.
    window.set_reading(true);
    settle();
    assert!(place(29).is_some());
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
    settle();
    assert!(place(29).is_none());
}

/// The window that gives several items new names (REN), with the models it shows through; every call
/// is noted.
struct NamesWindow {
    window: MainWindow,
    calls: Calls,
    batch: Batch,
    models: BatchModels,
}

impl NamesWindow {
    /// Over the files `names` of a folder that is on no disk, with one rule of the kind `kind`.
    fn over(window: MainWindow, names: &[&str], kind: RuleKind) -> NamesWindow {
        let calls = Calls::default();
        let record = calls.clone();
        window.on_batch_edited(move |field, text| record.note(format!("edited {field} {text}")));
        let record = calls.clone();
        window.on_batch_acted(move |name, value| record.note(format!("{name} {value}")));
        let record = calls.clone();
        window.on_batch_name_typed(move |text| record.note(format!("typed {text}")));
        window.on_batch_opens_row(|text, ctrl, shift, alt, meta| {
            let mods = Mods {
                ctrl,
                shift,
                alt,
                meta,
            };
            batch_key(&text, mods, Os::CURRENT).is_some()
        });
        let record = calls.clone();
        window.on_batch_accepted(move || record.note("accepted"));
        let record = calls.clone();
        window.on_dialog_cancelled(move || record.note("cancelled"));
        let record = calls.clone();
        window.on_app_menu_wanted(move |name| {
            record.note(format!("menu {name}"));
            false
        });
        let rows = names
            .iter()
            .map(|name| Arc::new(entry(name, EntryKind::File, 1)))
            .collect();
        let folder = std::env::temp_dir().join("없는 폴더");
        let paths = rf_ui::pane::Paths::in_folder(VPath::local(&folder).expect("an absolute path"));
        let mut batch = Batch::new(1, 0, Chosen { rows, paths });
        batch.add(kind);
        let names = NamesWindow {
            window,
            calls,
            batch,
            models: BatchModels::default(),
        };
        names.show();
        names.window.set_dialog(DialogKind::Batch);
        slint::platform::update_timers_and_animations();
        names
    }

    fn show(&self) {
        self.window.set_batch_view(self.models.view(&self.batch));
        slint::platform::update_timers_and_animations();
    }

    /// Changes the window and has the worker's answer to it shown.
    fn change(&mut self, change: impl FnOnce(&mut Batch)) {
        change(&mut self.batch);
        let token = rf_vfs::CancelToken::new();
        let vfs = rf_vfs::Vfs::with_local();
        let zone = jiff::tz::TimeZone::UTC;
        let look = Look::at(&self.batch.chosen, &vfs, &zone, &token);
        let (rules, known) = (self.batch.rules(), Known::default());
        let found = match self.batch.given() {
            Some(given) => plan_given(given, &self.batch.chosen, &look, || false).map(Ok),
            None => plan(&rules, &self.batch.chosen, &look, &known, || false),
        };
        self.batch.answer(Planned {
            id: self.batch.id,
            number: self.batch.number,
            found: found.expect("nobody stopped it"),
        });
        self.show();
    }

    fn one(&self, label: &str, role: AccessibleRole) -> ElementHandle {
        labelled(&self.window, label, role)
            .pop()
            .unwrap_or_else(|| panic!("no {label:?}"))
    }
}

/// Everything in it is reached and done with the keys (KEY-02), in the order it is read in.
#[test]
fn the_names_window_is_worked_with_the_keys_alone() {
    let mut names = NamesWindow::over(window(), &["a.txt", "b.txt"], RuleKind::Name);
    let keys = |names: &NamesWindow, keys: &[Key]| {
        for key in keys {
            press(&names.window, *key);
        }
        names.calls.take()
    };
    // The keys are in the field of the rule from the start.
    chord(&names.window, &["하"]);
    assert_eq!(names.calls.take(), ["edited 0 하"]);
    names.change(|batch| batch.type_text(rf_ui::batch::Field::Text, "하"));
    // The button after it asks for the variables, with the place of the cursor.
    assert_eq!(keys(&names, &[Key::Tab]), Vec::<String>::new());
    chord(&names.window, &[" "]);
    assert_eq!(names.calls.take(), ["menu batch-variables:3"]);
    // Both items are to have one name: the table, then 다음 문제, 프리셋 and 취소; 적용 is off.
    assert_eq!(keys(&names, &[Key::Tab, Key::DownArrow]), ["row 1"]);
    assert_eq!(keys(&names, &[Key::Tab, Key::Return]), ["next 0"]);
    assert_eq!(
        keys(&names, &[Key::Tab, Key::Return]),
        ["menu batch-presets"]
    );
    assert_eq!(keys(&names, &[Key::Tab, Key::Return]), ["cancelled"]);
    // Past the end the round starts anew, with the rules.
    names.change(|batch| {
        batch.add(RuleKind::Case);
        batch.choose(0);
    });
    assert_eq!(
        keys(&names, &[Key::Tab, Key::DownArrow]),
        ["choose 1"],
        "after 취소 the rules"
    );
    chord(&names.window, &[" "]);
    assert_eq!(names.calls.take(), ["toggle 0"]);
    chord(
        &names.window,
        &[&special(Key::Alt), &special(Key::DownArrow)],
    );
    assert_eq!(names.calls.take(), ["down 0"]);
    assert_eq!(keys(&names, &[Key::Delete]), ["remove 0"]);
    assert_eq!(keys(&names, &[Key::Tab, Key::Return]), ["menu batch-kinds"]);
    press_shifted(&names.window, Key::Tab);
    press_shifted(&names.window, Key::Tab);
    assert_eq!(keys(&names, &[Key::Return]), ["cancelled"]);
    // Esc closes it from anywhere.
    assert_eq!(keys(&names, &[Key::Tab, Key::Escape]), ["cancelled"]);
}

/// The last syllable is still being composed as the user goes for `{ }`: it is in the text before the
/// menu opens, and the variable goes after it (`controller::composed` puts it there).
#[test]
fn a_syllable_being_composed_stays_when_the_variables_are_asked_for() {
    let names = NamesWindow::over(window(), &["a.txt", "b.txt"], RuleKind::Name);
    commit_composition(&names.window, "여");
    compose(&names.window, "러");
    assert_eq!(names.calls.take(), ["edited 0 여"]);
    commit_composition(&names.window, "러");
    let braces = names.one("변수 넣기", AccessibleRole::Button);
    click_on(&names.window, &braces);
    assert_eq!(
        names.calls.take(),
        ["edited 0 여러", "menu batch-variables:6"]
    );
}

/// A rule whose fields are choices and boxes, and Enter once nothing is in the way.
#[test]
fn choices_boxes_and_enter_in_the_names_window() {
    let mut names = NamesWindow::over(window(), &["a.txt", "b.txt"], RuleKind::Case);
    names.change(|_| {});
    // No field with a text: the keys are on the first choice.
    press(&names.window, Key::RightArrow);
    assert_eq!(names.calls.take(), ["part 1"]);
    press(&names.window, Key::LeftArrow);
    assert_eq!(names.calls.take(), Vec::<String>::new(), "it is the first");
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), Vec::<String>::new(), "no name changes");
    names.change(|batch| batch.choose_of(rf_ui::batch::Field::Letters, 1));
    press(&names.window, Key::Tab);
    press(&names.window, Key::LeftArrow);
    assert_eq!(names.calls.take(), ["part 101"]);
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["accepted"]);

    names.change(|batch| {
        batch.remove();
        batch.add(RuleKind::Tidy);
    });
    chord(&names.window, &[" "]);
    assert_eq!(names.calls.take(), ["flip 0"]);
    // What it says for those who hear it.
    let row = &labelled(&names.window, "a.txt", AccessibleRole::ListItem)[0];
    assert_eq!(row.accessible_description().as_deref(), Some(""));
    names.change(|batch| {
        batch.remove();
        batch.add(RuleKind::Name);
        batch.type_text(rf_ui::batch::Field::Text, "하나");
    });
    let row = &labelled(&names.window, "a.txt", AccessibleRole::ListItem)[0];
    let says = row.accessible_description().expect("what becomes of it");
    assert!(says.starts_with("새 이름: 하나.txt, "), "{says}");
    names.calls.take();

    // A rule without fields, chosen from the menu of 규칙 추가, leaves the keys with the rules.
    names.change(|batch| {
        batch.remove();
        batch.add(RuleKind::Extension);
        batch.type_text(rf_ui::batch::Field::Extension, "md");
    });
    press_shifted(&names.window, Key::Tab);
    press(&names.window, Key::Return);
    let calls = names.calls.take();
    assert!(
        matches!(calls.as_slice(), [one] if one.starts_with("menu batch-kinds")),
        "{calls:?}"
    );
    names.change(|batch| batch.add(RuleKind::Compose));
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["accepted"]);
}

/// In the smallest window, at every look and in both languages: the window lies in it whole, each
/// kind of rule can be reached with its fields side by side in their column, and the table has room.
#[test]
fn the_names_window_fits_the_smallest_window() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let mut names = NamesWindow::over(window, &["a.txt", "b.txt"], RuleKind::Name);
    for (density, font) in [
        (Density::Compact, FontScale::Normal),
        (Density::Roomy, FontScale::Largest),
    ] {
        ui_bridge::show_theme(&names.window, &scaled_light(density, font));
        for lang in [Lang::Ko, Lang::En] {
            ui_bridge::speak_in(&names.window, &Localizer::new(lang));
            let words = Localizer::new(lang);
            let say = |key: &str| words.text(key, &[]);
            for kind in RuleKind::ALL {
                names.change(|batch| {
                    batch.remove();
                    batch.add(kind);
                });
                let what = format!("{lang:?} {font:?} {kind:?}");
                let frame = names.one(&say("batch-window"), AccessibleRole::Groupbox);
                let (top, left, right, bottom) = edges(&frame);
                assert!(
                    left >= 0.0 && top >= 0.0 && right <= 900.0 && bottom <= 560.0,
                    "{what}: the window reaches {right} × {bottom}"
                );
                let foot = [
                    names.one(&say("batch-presets"), AccessibleRole::Button),
                    names.one(&say("common-cancel"), AccessibleRole::Button),
                    names.one(&say("batch-apply"), AccessibleRole::Button),
                ];
                lies_in_a_row(&frame, &foot, 20.0, &what);
                let table = names.one(&say("batch-names"), AccessibleRole::List);
                let (_, table_left, _, _) = edges(&table);
                assert!(
                    table.size().height > 150.0 && table.size().width > 300.0,
                    "{what}: the table is {:?}",
                    table.size()
                );
                // Of a choice each part shows before the table begins.
                for role in [
                    AccessibleRole::RadioButton,
                    AccessibleRole::TextInput,
                    AccessibleRole::Checkbox,
                ] {
                    let parts = ElementHandle::find_by_element_type_name(&names.window, "FieldRow");
                    for field in parts {
                        let of = field.query_descendants().match_accessible_role(role);
                        for part in of.find_all() {
                            let (_, _, right, _) = edges(&part);
                            let label = part.accessible_label().unwrap_or_default();
                            assert!(right <= table_left, "{what}: {label} reaches {right}");
                        }
                    }
                }
            }
        }
    }
}

/// The window over the files `old`, for which the names `new` came whole.
fn given_window(window: MainWindow, old: &[&str], new: &[&str]) -> NamesWindow {
    let mut names = NamesWindow::over(window, old, RuleKind::Name);
    let given = Given {
        names: new.iter().map(|name| Some((*name).to_owned())).collect(),
    };
    names.change(|batch| assert!(batch.give(given)));
    names.calls.take();
    names
}

/// The field in which the name of a row is written, while it is there.
fn name_field(names: &NamesWindow) -> Option<ElementHandle> {
    labelled(&names.window, "새 이름", AccessibleRole::TextInput).pop()
}

/// F2 opens the field of the row that the keys are on, with the part before the extension selected;
/// Enter ends the row, and only the next one is 적용; Esc takes back what was typed.
#[test]
fn a_row_of_names_that_came_whole_is_written_by_hand() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "다.txt"]);
    assert!(name_field(&names).is_none());
    // The keys are on the table from the start.
    press(&names.window, Key::DownArrow);
    assert_eq!(names.calls.take(), ["row 1"]);
    names.change(|batch| batch.go_to_row(1));
    press(&names.window, Key::F2);
    assert_eq!(names.calls.take(), ["edit 1"]);
    names.change(|batch| batch.edit(1));
    let field = name_field(&names).expect("the field");
    assert_eq!(field.accessible_value().as_deref(), Some("다.txt"));
    let row = labelled(&names.window, "b.txt", AccessibleRole::ListItem).remove(0);
    let ((top, left, right, bottom), within) = (edges(&field), edges(&row));
    assert!(
        top >= within.0 - 0.5
            && bottom <= within.3 + 0.5
            && left > within.1
            && right <= within.2 + 0.5,
        "the field lies in its row: {top} {left} {right} {bottom}, {within:?}"
    );
    // What is typed takes the place of the part before the extension.
    chord(&names.window, &["나"]);
    assert_eq!(names.calls.take(), ["typed 나.txt"]);
    names.change(|batch| batch.type_name("나.txt"));
    // An answer that comes meanwhile leaves the field, its text and its keys.
    chord(&names.window, &["비"]);
    assert_eq!(names.calls.take(), ["typed 나비.txt"]);
    names.change(|batch| batch.type_name("나비.txt"));
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["done 0"]);
    names.change(Batch::finish_edit);
    assert!(name_field(&names).is_none());
    press(&names.window, Key::UpArrow);
    assert_eq!(
        names.calls.take(),
        ["row 0"],
        "the keys are on the table again"
    );
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["accepted"]);

    // Esc ends the row, and not the window.
    names.change(|batch| batch.edit(1));
    chord(&names.window, &["x"]);
    press(&names.window, Key::Escape);
    assert_eq!(names.calls.take(), ["typed x.txt", "back 0"]);
    names.change(Batch::drop_edit);
    assert!(name_field(&names).is_none());
    // The same row once more: with its own name again, and not with what was typed before.
    names.change(|batch| batch.edit(1));
    let field = name_field(&names).expect("the field");
    assert_eq!(field.accessible_value().as_deref(), Some("나비.txt"));
    // Tab takes what is typed along, and the keys go on.
    press(&names.window, Key::Tab);
    assert_eq!(names.calls.take(), ["done 0"]);
    names.change(Batch::finish_edit);
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["cancelled"]);
}

/// 다음 문제 goes to the row, and F2 writes its name from there too.
#[test]
fn a_row_with_something_in_its_way_is_written_from_the_button_that_finds_it() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "가.txt"]);
    press(&names.window, Key::Tab);
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["next 0"]);
    names.change(Batch::go_to_trouble);
    press(&names.window, Key::F2);
    assert_eq!(names.calls.take(), ["edit 1"]);
    names.change(|batch| batch.edit(1));
    chord(&names.window, &["나"]);
    names.change(|batch| batch.type_name("나.txt"));
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["typed 나.txt", "done 0"]);
    names.change(Batch::finish_edit);
    // The button is gone, and the keys are on the table.
    assert!(labelled(&names.window, "다음 문제", AccessibleRole::Button).is_empty());
    press(&names.window, Key::UpArrow);
    assert_eq!(names.calls.take(), ["row 0"]);
}

/// Enter that is held down ends the row, and gives no names.
#[test]
fn enter_that_is_held_gives_no_names() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "다.txt"]);
    names.change(|batch| batch.edit(0));
    let text: SharedString = special(Key::Return).into();
    let send = |names: &NamesWindow, event| names.window.window().dispatch_event(event);
    send(&names, WindowEvent::KeyPressed { text: text.clone() });
    assert_eq!(names.calls.take(), ["done 0"]);
    names.change(Batch::finish_edit);
    for _ in 0..2 {
        send(&names, WindowEvent::KeyPressRepeated { text: text.clone() });
    }
    assert_eq!(names.calls.take(), Vec::<String>::new());
}

#[test]
fn a_double_click_opens_the_field_of_its_row() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "다.txt"]);
    let row = |names: &NamesWindow, name: &str| {
        labelled(&names.window, name, AccessibleRole::ListItem).remove(0)
    };
    for _ in 0..2 {
        click_on(&names.window, &row(&names, "b.txt"));
    }
    assert_eq!(names.calls.take(), ["row 1", "row 1", "edit 1"]);
    names.change(|batch| batch.edit(1));
    chord(&names.window, &["나"]);
    names.change(|batch| batch.type_name("나.txt"));
    assert_eq!(names.calls.take(), ["typed 나.txt"]);
    // Straight to another row: the first click ends the row before, and the worker answers for it before
    // the second.
    run_for(600);
    click_on(&names.window, &row(&names, "a.txt"));
    names.change(|batch| batch.go_to_row(0));
    assert!(name_field(&names).is_none());
    click_on(&names.window, &row(&names, "a.txt"));
    assert_eq!(names.calls.take(), ["row 0", "row 0", "edit 0"]);
    names.change(|batch| batch.edit(0));
    let field = name_field(&names).expect("the field");
    assert_eq!(field.accessible_value().as_deref(), Some("가.txt"));
    chord(&names.window, &["하"]);
    assert_eq!(names.calls.take(), ["typed 하.txt"]);

    // The names that rules make are not written by hand.
    names.change(Batch::take_back);
    run_for(600);
    for _ in 0..2 {
        click_on(&names.window, &row(&names, "b.txt"));
    }
    press(&names.window, Key::F2);
    assert_eq!(names.calls.take(), ["row 1", "row 1"]);
}

/// The names window over sixty files, more than its table shows.
fn long_given_window() -> NamesWindow {
    let old: Vec<String> = (0..60).map(|at| format!("{at:02}.txt")).collect();
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    let new: Vec<String> = (0..60).map(|at| format!("여행 {at}.txt")).collect();
    let new: Vec<&str> = new.iter().map(String::as_str).collect();
    given_window(window(), &old, &new)
}

/// Turns the wheel over the table of names, by `by` pixels upwards, and lets the table come to rest.
fn wheel_over_names(names: &NamesWindow, by: f32) {
    let (top, left, ..) = edges(&names.one("바뀔 이름", AccessibleRole::List));
    names
        .window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(left + 20.0, top + 20.0),
            delta_x: 0.0,
            delta_y: by,
        });
    run_for(1_000);
}

/// A press brings the whole of a row in sight that an end of the table cuts off, and the pointer is still
/// on that row for the second press.
#[test]
fn a_double_click_opens_the_field_of_a_row_that_is_cut_off() {
    let mut names = long_given_window();
    let button = slint::platform::PointerEventButton::Left;
    for below in [true, false] {
        wheel_over_names(&names, 10_000.0);
        let table = edges(&names.one("바뀔 이름", AccessibleRole::List));
        let row = edges(&names.one("00.txt", AccessibleRole::ListItem));
        let line = row.3 - row.0;
        // Half a row shows at that end.
        let over = (table.3 - table.0) % line;
        let by = if below {
            line + (line / 2.0 - over).rem_euclid(line)
        } else {
            line * 1.5
        };
        wheel_over_names(&names, -by);
        let end = if below { table.3 } else { table.0 };
        let (at, strip) = (0..60)
            .find_map(|at| {
                let row = labelled(
                    &names.window,
                    &format!("{at:02}.txt"),
                    AccessibleRole::ListItem,
                );
                let row = edges(row.first()?);
                let cut = row.0 + 2.0 < end && end < row.3 - 2.0;
                cut.then(|| (at, (row.0.max(table.0), row.3.min(table.3))))
            })
            .expect("a row that is cut off");
        let position = LogicalPosition::new(table.1 + 20.0, strip.0.midpoint(strip.1));
        for _ in 0..2 {
            let send = |event| names.window.window().dispatch_event(event);
            send(WindowEvent::PointerPressed { position, button });
            names.change(|batch| batch.go_to_row(at));
            let send = |event| names.window.window().dispatch_event(event);
            send(WindowEvent::PointerReleased { position, button });
        }
        let row = format!("row {at}");
        assert_eq!(
            names.calls.take(),
            [row.clone(), row, format!("edit {at}")],
            "below: {below}"
        );
        names.change(|batch| batch.edit(at));
        let field = edges(&name_field(&names).expect("the field"));
        assert!(
            field.0 >= table.0 && field.3 <= table.3,
            "{field:?} {table:?}"
        );
        names.change(Batch::drop_edit);
    }
}

/// The wheel takes a row out of sight while its name is being written: the field keeps the keys and the
/// syllable that is being composed, and the row comes back with the next letter.
#[test]
fn a_row_scrolled_out_of_sight_is_still_written() {
    let mut names = long_given_window();
    for (at, away, first, last) in [(0, -10_000.0, "여", "러"), (59, 10_000.0, "바", "다")] {
        names.change(|batch| {
            batch.go_to_row(at);
            batch.edit(at);
        });
        run_for(50);
        let old = format!("{at:02}.txt");
        let in_sight = |names: &NamesWindow| {
            let (top, _, _, bottom) = edges(&names.one("바뀔 이름", AccessibleRole::List));
            labelled(&names.window, &old, AccessibleRole::ListItem)
                .iter()
                .map(edges)
                .any(|row| row.0 >= top - 0.5 && row.3 <= bottom + 0.5)
        };
        let scroll_away = |names: &NamesWindow| {
            wheel_over_names(names, away);
            assert!(!in_sight(names));
            // A key and any event of the pointer look whether the field that has the keys can be seen.
            let position = LogicalPosition::new(5.0, 5.0);
            let window = names.window.window();
            window.dispatch_event(WindowEvent::PointerMoved { position });
            assert!(name_field(names).is_some());
        };
        assert!(in_sight(&names), "{at}");
        commit_composition(&names.window, first);
        names.change(|batch| batch.type_name(&format!("{first}.txt")));
        compose(&names.window, last);
        names.calls.take();
        scroll_away(&names);
        // Enter still ends the syllable alone.
        press(&names.window, Key::Return);
        assert_eq!(names.calls.take(), Vec::<String>::new());
        commit_composition(&names.window, last);
        let new = format!("{first}{last}.txt");
        assert_eq!(names.calls.take(), [format!("typed {new}")]);
        names.change(|batch| batch.type_name(&new));
        run_for(50);
        assert!(in_sight(&names), "{at}: what is written shows in its row");
        scroll_away(&names);
        compose(&names.window, last);
        run_for(50);
        assert!(in_sight(&names), "{at}: so does what is being composed");
        compose(&names.window, "");
        assert_eq!(names.calls.take(), Vec::<String>::new());

        scroll_away(&names);
        press(&names.window, Key::Return);
        assert_eq!(names.calls.take(), ["done 0"]);
        names.change(Batch::finish_edit);
        press(&names.window, Key::Return);
        assert_eq!(names.calls.take(), ["accepted"]);

        names.change(|batch| batch.edit(at));
        run_for(50);
        scroll_away(&names);
        press(&names.window, Key::Escape);
        assert_eq!(names.calls.take(), ["back 0"]);
        names.change(Batch::drop_edit);
        press(&names.window, Key::Escape);
        assert_eq!(names.calls.take(), ["cancelled"]);
    }
}

/// Enter in the middle of a syllable ends the syllable alone, and a click on another row comes after it
/// (`controller::composed` puts it into the field first).
#[test]
fn a_syllable_being_composed_in_a_row_stays() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "다.txt"]);
    names.change(|batch| batch.edit(0));
    commit_composition(&names.window, "여");
    compose(&names.window, "러");
    names.calls.take();
    for key in [Key::Return, Key::Tab] {
        press(&names.window, key);
        assert_eq!(names.calls.take(), Vec::<String>::new());
    }
    // The answer of the worker comes meanwhile: the syllable is still there to be ended.
    names.change(|batch| batch.type_name("여.txt"));
    commit_composition(&names.window, "러");
    assert_eq!(names.calls.take(), ["typed 여러.txt"]);
    press(&names.window, Key::Return);
    assert_eq!(names.calls.take(), ["done 0"]);
}

/// While the names are there the rules rest: nothing of them takes a click or a key, and what brings them
/// back is a button that Tab reaches.
#[test]
fn the_rules_rest_while_the_names_came_whole() {
    let mut names = given_window(window(), &["a.txt", "b.txt"], &["가.txt", "다.txt"]);
    for button in ["규칙 추가", "규칙 지우기", "프리셋"] {
        let button = names.one(button, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(false));
        click_on(&names.window, &button);
    }
    let rule = ElementHandle::find_by_element_type_name(&names.window, "RuleRow").next();
    click_on(&names.window, &rule.expect("the rule still shows"));
    assert_eq!(names.calls.take(), Vec::<String>::new());
    assert!(
        ElementHandle::find_by_element_type_name(&names.window, "FieldRow")
            .next()
            .is_none()
    );

    // The table, 취소, 적용, 제안 버리기, and round again.
    let round = |names: &NamesWindow| {
        press(&names.window, Key::Tab);
        press(&names.window, Key::Return);
        names.calls.take()
    };
    for does in ["cancelled", "accepted", "drop 0"] {
        assert_eq!(round(&names), [does]);
    }
    press(&names.window, Key::Tab);
    press(&names.window, Key::DownArrow);
    assert_eq!(names.calls.take(), ["row 1"]);
    for does in ["drop 0", "accepted", "cancelled"] {
        press_shifted(&names.window, Key::Tab);
        press(&names.window, Key::Return);
        assert_eq!(names.calls.take(), [does]);
    }
    let drop = names.one("제안 버리기", AccessibleRole::Button);
    click_on(&names.window, &drop);
    assert_eq!(names.calls.take(), ["drop 0"]);
    names.change(Batch::take_back);
    assert!(labelled(&names.window, "제안 버리기", AccessibleRole::Button).is_empty());
    // The keys are on the rules.
    press(&names.window, Key::Delete);
    assert_eq!(names.calls.take(), ["remove 0"]);
}

/// In the smallest window, at every look and in both languages, what is said of the names and the button
/// under it show whole beside the table; the field of a row far down lies in its row.
#[test]
fn given_names_fit_the_smallest_window() {
    let window = window();
    window.window().set_size(LogicalSize::new(900.0, 560.0));
    let old: Vec<String> = (1..=1_000).map(|at| format!("{at:04}.txt")).collect();
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    let new: Vec<String> = (1..=1_000).map(|at| format!("여행 {at}.txt")).collect();
    let new: Vec<&str> = new.iter().map(String::as_str).collect();
    let mut names = given_window(window, &old, &new);
    for (density, font) in [
        (Density::Compact, FontScale::Normal),
        (Density::Roomy, FontScale::Largest),
    ] {
        ui_bridge::show_theme(&names.window, &scaled_light(density, font));
        for lang in [Lang::Ko, Lang::En] {
            ui_bridge::speak_in(&names.window, &Localizer::new(lang));
            let words = Localizer::new(lang);
            let say = |key: &str| words.text(key, &[]);
            names.show();
            run_for(50);
            let what = format!("{lang:?} {font:?}");
            let note = names
                .batch
                .given()
                .map(|_| names.window.get_batch_view().note);
            let note = note.expect("the names");
            let note = names.one(&note, AccessibleRole::Text);
            let drop = names.one(&say("batch-drop"), AccessibleRole::Button);
            let foot = names.one(&say("batch-presets"), AccessibleRole::Button);
            let table = names.one(&say("batch-names"), AccessibleRole::List);
            let (note, drop) = (edges(&note), edges(&drop));
            let (_, table_left, ..) = edges(&table);
            assert!(note.2 <= table_left && drop.2 <= table_left, "{what}");
            assert!(
                note.3 <= drop.0 && drop.3 <= edges(&foot).0,
                "{what}: {note:?} {drop:?}"
            );

            names.change(|batch| {
                batch.go_to_row(700);
                batch.edit(700);
            });
            run_for(50);
            let label = say("batch-to");
            let field = names.one(&label, AccessibleRole::TextInput);
            let row = names.one("0701.txt", AccessibleRole::ListItem);
            let (field, row, table) = (edges(&field), edges(&row), edges(&table));
            assert!(
                field.0 >= row.0 - 0.5 && field.3 <= row.3 + 0.5,
                "{what}: {field:?} {row:?}"
            );
            assert!(
                field.0 >= table.0 && field.3 <= table.3,
                "{what}: {field:?} {table:?}"
            );
            names.change(|batch| {
                batch.drop_edit();
                batch.go_to_row(0);
            });
        }
    }
}

/// Of ten thousand names only the rows in sight are made, and the table stays where it is while the
/// rules change.
#[test]
fn the_names_window_makes_only_the_rows_in_sight() {
    let names: Vec<String> = (1..=10_000).map(|at| format!("{at:05}.txt")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut names = NamesWindow::over(window(), &names, RuleKind::Name);
    names.change(|batch| batch.type_text(rf_ui::batch::Field::Text, "{name}a"));
    let made = |names: &NamesWindow| -> Vec<SharedString> {
        ElementHandle::find_by_element_type_name(&names.window, "NameRow")
            .filter_map(|row| row.accessible_label())
            .collect()
    };
    let first = made(&names);
    assert!((5..60).contains(&first.len()), "{} rows", first.len());
    assert!(first.contains(&"00001.txt".into()));

    names.change(|batch| batch.go_to_row(5_000));
    // The list goes there once it is laid out again.
    run_for(50);
    let there = made(&names);
    assert!(there.contains(&"05001.txt".into()), "{there:?}");
    names.change(|batch| batch.type_text(rf_ui::batch::Field::Text, "{name}b"));
    run_for(50);
    let still = made(&names);
    assert!(still.contains(&"05001.txt".into()), "{still:?}");
    assert!(still.len() < 60);
}

/// The window that compares two folders, `size` wide and high, with a folder that both have, what is
/// in it, and a folder of one side alone, on the testing backend; and what it asks for.
fn compare_window(size: (f32, f32)) -> (CompareWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_compare_window().expect("CompareWindow builds");
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(size.0, size.1));
    window.set_left_name("원본".into());
    window.set_right_name("백업".into());
    window.set_mode_says("왼쪽에 새로 생긴 것과 바뀐 것을 오른쪽으로 복사합니다.".into());
    let kind = |sign, name: &str, shown| CompareKind {
        sign,
        name: name.into(),
        count: "2".into(),
        shown,
    };
    window.set_kinds(ModelRc::from([
        kind(CompareSign::OnlyLeft, "왼쪽에만", true),
        kind(CompareSign::Same, "같음", false),
    ]));
    window.set_kinds_text("왼쪽에만 2같음 2".into());
    let row = |name: &str, depth, sign| CompareRow {
        name: name.into(),
        depth,
        sign,
        icon: "file".into(),
        ..CompareRow::default()
    };
    window.set_rows(ModelRc::from([
        CompareRow {
            icon: "folder".into(),
            folds: true,
            ..row("문서", 0, CompareSign::Folder)
        },
        CompareRow {
            left_size: "51 KB".into(),
            left_time: "2026-12-20 15:30".into(),
            does: CompareDoes::ToRight,
            act: "오른쪽으로 복사".into(),
            spoken: "왼쪽에만, 오른쪽으로 복사".into(),
            picked: true,
            ..row("보고서.docx", 1, CompareSign::OnlyLeft)
        },
        CompareRow {
            icon: "folder".into(),
            folds: true,
            folded: true,
            act: "그대로 두기".into(),
            ..row("옛 자료", 0, CompareSign::OnlyRight)
        },
    ]));
    window.set_foot("오른쪽으로 1개 (51 KB)".into());
    window.set_can_keep(true);
    window.set_keeps(true);
    window.set_can_sync(true);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_basis_chosen(move |which| record.note(format!("basis {which}")));
    let record = calls.clone();
    window.on_mode_chosen(move |which| record.note(format!("mode {which}")));
    let record = calls.clone();
    window.on_kind_toggled(move |which| record.note(format!("kind {which}")));
    let record = calls.clone();
    window.on_key(move |text, ctrl, shift, _, _| {
        record.note(format!("key {text:?} {ctrl} {shift}"));
        true
    });
    let record = calls.clone();
    window.on_row_pressed(move |line, more, through| {
        record.note(format!("pressed {line} {more} {through}"));
    });
    let record = calls.clone();
    window.on_row_opened(move |line| record.note(format!("opened {line}")));
    let record = calls.clone();
    window.on_fold_toggled(move |line| record.note(format!("fold {line}")));
    let record = calls.clone();
    window.on_menu_asked(move |line, _, _| record.note(format!("menu {line}")));
    let record = calls.clone();
    window.on_choice_made(move |which| record.note(format!("choice {which}")));
    let record = calls.clone();
    window.on_answered(move |yes| record.note(format!("answered {yes}")));
    let record = calls.clone();
    window.on_note_seen(move || record.note("seen"));
    window.show().expect("the window shows");
    settle();
    calls.take();
    (window, calls)
}

/// Presses `key` alone in the window of the comparison, and what it asked for then.
fn pressed(window: &CompareWindow, calls: &Calls, key: Key) -> Vec<String> {
    let text = SharedString::from(special(key));
    let own = window.window();
    own.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    own.dispatch_event(WindowEvent::KeyReleased { text });
    settle();
    calls.take()
}

#[test]
fn the_keys_go_round_the_window_that_compares_folders() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let press = |key| pressed(&window, &calls, key);
    // The table has them first, and Rust knows what they do there.
    assert_eq!(press(Key::DownArrow).len(), 1);
    assert_eq!(press(Key::Tab), Vec::<String>::new());
    assert_eq!(press(Key::Space), ["Swap"]);
    press(Key::Tab);
    assert_eq!(press(Key::RightArrow), ["basis 1"]);
    press(Key::Tab);
    assert_eq!(press(Key::LeftArrow), ["mode 2"]);
    press(Key::Tab);
    press(Key::RightArrow);
    assert_eq!(press(Key::Return), ["kind 1"]);
    press(Key::Tab);
    assert_eq!(press(Key::Space), ["Keep"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["Again"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["Sync"]);
    // On, and what cannot be reached is passed over.
    press(Key::Tab);
    assert!(press(Key::Space)[0].starts_with("key"));
    window.set_can_keep(false);
    window.set_kinds(ModelRc::default());
    for _ in 0..4 {
        press(Key::Tab);
    }
    assert_eq!(press(Key::Return), ["Again"]);
    // An arrow leads back to the table, whose key it is.
    assert!(press(Key::DownArrow)[0].starts_with("key"));
    assert!(press(Key::Return)[0].starts_with("key"));
}

#[test]
fn a_screen_reader_learns_what_the_comparison_shows() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let one = |label: &str, role| {
        let found = labelled_in(&window, label, role);
        assert_eq!(found.len(), 1, "{label}");
        found.into_iter().next().expect("one")
    };
    let row = one("보고서.docx", AccessibleRole::ListItem);
    assert_eq!(
        row.accessible_description().as_deref(),
        Some("왼쪽에만, 오른쪽으로 복사")
    );
    assert_eq!(row.accessible_item_selected(), Some(true));
    row.invoke_accessible_default_action();
    assert_eq!(calls.take(), ["pressed 1 false false"]);
    let folder = one("옛 자료", AccessibleRole::ListItem);
    folder.invoke_accessible_expand_action();
    assert_eq!(calls.take(), ["fold 2"]);
    for (label, asks) in [("내용까지", "basis 1"), ("똑같이 만들기", "mode 1")] {
        one(label, AccessibleRole::RadioButton).invoke_accessible_default_action();
        assert_eq!(calls.take(), [asks]);
    }
    for (label, asks) in [("다시 비교", "Again"), ("동기화", "Sync")] {
        one(label, AccessibleRole::Button).invoke_accessible_default_action();
        assert_eq!(calls.take(), [asks]);
    }
    // While something goes on, the button stops it.
    window.set_busy(true);
    window.set_can_stop(true);
    one("중지", AccessibleRole::Button).invoke_accessible_default_action();
    assert_eq!(calls.take(), ["Stop"]);
}

#[test]
fn the_pointer_picks_folds_and_asks_in_the_comparison() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let own = window.window();
    let row = |label: &str| {
        let found = labelled_in(&window, label, AccessibleRole::ListItem);
        found.into_iter().next().expect("the row")
    };
    let click = |x: f32, y: f32, button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerMoved { position });
        own.dispatch_event(WindowEvent::PointerPressed { position, button });
        own.dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
        calls.take()
    };
    let left = slint::platform::PointerEventButton::Left;
    let right = slint::platform::PointerEventButton::Right;
    let (x, y) = middle(&row("보고서.docx"));
    assert_eq!(click(x, y, left), ["pressed 1 false false"]);
    assert_eq!(click(x, y, left), ["pressed 1 false false", "opened 1"]);
    assert_eq!(click(x, y, right), ["menu 1"]);
    // The little arrow folds, and does not pick.
    let at = row("옛 자료").absolute_position();
    let (_, y) = middle(&row("옛 자료"));
    assert_eq!(click(at.x + 15.0, y, left), ["fold 2"]);
    // What is to be done opens the menu of its row.
    let act = ElementHandle::find_by_element_id(&window, "TableRow::act-touch").next();
    let (x, y) = middle(&act.expect("the action"));
    assert_eq!(click(x, y, left), ["menu 1"]);
    // A line of the menu, which closes with it.
    let choice = |title: &str| CompareChoice {
        title: title.into(),
        keys: SharedString::default(),
    };
    window.set_choices(ModelRc::from([
        choice("오른쪽으로 복사"),
        choice("그대로 두기"),
    ]));
    window.invoke_show_menu(300.0, 300.0);
    settle();
    let shown = || labelled_in(&window, "그대로 두기", AccessibleRole::ListItem);
    // Where a line is, is told from the corner of the menu.
    let (x, y) = middle(&shown()[0]);
    assert_eq!(click(300.0 + x, 300.0 + y, left), ["choice 1"]);
    assert_eq!(shown().len(), 0);
}

#[test]
fn the_menu_and_the_question_of_the_comparison_take_the_keys() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let choice = |title: &str| CompareChoice {
        title: title.into(),
        keys: SharedString::default(),
    };
    window.set_choices(ModelRc::from([
        choice("오른쪽으로 복사"),
        choice("그대로 두기"),
    ]));
    window.invoke_show_menu_of_line(1);
    settle();
    calls.take();
    assert_eq!(
        pressed(&window, &calls, Key::DownArrow),
        Vec::<String>::new()
    );
    assert_eq!(pressed(&window, &calls, Key::Return), ["choice 1"]);
    // It closed, and the table has the keys again.
    assert!(pressed(&window, &calls, Key::DownArrow)[0].starts_with("key"));

    window.set_question(ConfirmView {
        serial: 1,
        title: "동기화하면서 2개를 삭제할까요?".into(),
        question: "계속할까요?".into(),
        ok_text: "동기화".into(),
        cancel_text: "취소".into(),
        ..ConfirmView::default()
    });
    window.set_asks(true);
    settle();
    calls.take();
    // A key that is still held since it brought the question up does not answer it, and neither does the
    // shortcut that asked for the sync.
    let own = window.window();
    let enter = SharedString::from(special(Key::Return));
    let control = SharedString::from(special(Key::Control));
    own.dispatch_event(WindowEvent::KeyPressRepeated {
        text: enter.clone(),
    });
    own.dispatch_event(WindowEvent::KeyPressed {
        text: control.clone(),
    });
    pressed(&window, &calls, Key::Return);
    own.dispatch_event(WindowEvent::KeyReleased { text: control });
    settle();
    assert_eq!(calls.take(), Vec::<String>::new());
    assert_eq!(pressed(&window, &calls, Key::Return), ["answered true"]);
    assert_eq!(pressed(&window, &calls, Key::Escape), ["answered false"]);
    window.set_asks(false);
    settle();
    assert!(pressed(&window, &calls, Key::DownArrow)[0].starts_with("key"));
}

/// The window has the focus itself: what the keys are on is said by what has it.
#[test]
fn a_screen_reader_follows_the_keys_in_the_comparison() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let said = || {
        let found = ElementHandle::find_by_element_id(&window, "CompareWindow::keys-of-window");
        let keys = found.into_iter().next().expect("what has the keys");
        let says = keys.accessible_description().unwrap_or_default();
        (
            keys.accessible_label().unwrap_or_default().to_string(),
            says.to_string(),
        )
    };
    window.set_current(1);
    let (name, says) = said();
    assert_eq!(name, "보고서.docx");
    assert_eq!(says, "왼쪽에만, 오른쪽으로 복사");
    let mut names = Vec::new();
    for _ in 0..7 {
        pressed(&window, &calls, Key::Tab);
        names.push(said().0);
    }
    assert_eq!(
        names,
        [
            "왼쪽과 오른쪽 바꾸기",
            "비교 기준: 크기와 날짜",
            "동기화 방식: 업데이트",
            "왼쪽에만",
            "삭제한 것과 바뀐 옛 파일을 휴지통에 남기기",
            "다시 비교",
            "동기화",
        ]
    );
    assert_eq!(said().1, "오른쪽으로 1개 (51 KB)");
}

/// Once a job is put together or runs, the ways do not change, and they show it.
#[test]
fn the_ways_are_off_while_a_sync_runs() {
    let (window, calls) = compare_window((1000.0, 640.0));
    let off = |label: &str, role| {
        let one = labelled_in(&window, label, role);
        one[0].invoke_accessible_default_action();
        (one[0].accessible_enabled(), calls.take())
    };
    let ways = [
        ("내용까지", AccessibleRole::RadioButton),
        ("똑같이 만들기", AccessibleRole::RadioButton),
        (
            "삭제한 것과 바뀐 옛 파일을 휴지통에 남기기",
            AccessibleRole::Checkbox,
        ),
    ];
    window.set_busy(true);
    for (label, role) in ways {
        assert_eq!(off(label, role), (Some(false), Vec::new()), "{label}");
    }
    // A comparison starts anew with another way.
    window.set_comparing(true);
    for (label, role) in ways {
        let (enabled, asked) = off(label, role);
        assert_eq!((enabled, asked.len()), (Some(true), 1), "{label}");
    }
}

/// The kinds go with the table while the keys are on one of them.
#[test]
fn the_keys_go_to_the_table_when_the_kinds_are_gone() {
    let (window, calls) = compare_window((1000.0, 640.0));
    for _ in 0..4 {
        pressed(&window, &calls, Key::Tab);
    }
    assert_eq!(pressed(&window, &calls, Key::Space), ["kind 0"]);
    window.set_kinds(ModelRc::default());
    window.set_kinds_text(SharedString::default());
    settle();
    assert!(pressed(&window, &calls, Key::Space)[0].starts_with("key"));
}

/// However deep an item is, there is room for its name, and the date beside it is not written over.
#[test]
fn an_item_in_many_folders_has_room_for_its_name() {
    let (window, _calls) = compare_window((760.0, 520.0));
    let mut row = window.get_rows().row_data(1).expect("a row");
    row.depth = 60;
    row.name = "a name that is long enough to go on for a while.txt".into();
    window.set_rows(ModelRc::from([row]));
    settle();
    let found = |id: &str| {
        let found = ElementHandle::find_by_element_id(&window, id);
        let one = found.into_iter().next().expect("one");
        (one.absolute_position().x, one.size().width)
    };
    let (cell_at, cell) = found("TableRow::name-cell");
    let (name_at, name) = found("TableRow::name-text");
    assert!(name >= 30.0, "{name}");
    assert!(name_at + name <= cell_at + cell + 0.5);
}

/// In the smallest window, with the largest text, in the language with the longer words, every way and
/// every button is whole.
#[test]
fn the_window_that_compares_folders_fits_where_it_is_smallest() {
    let (window, _calls) = compare_window((760.0, 520.0));
    for (lang, scale) in [(Lang::Ko, 100), (Lang::Ko, 130), (Lang::En, 130)] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        window.set_font_scale(scale);
        settle();
        let mut seen = 0;
        for role in [
            AccessibleRole::Button,
            AccessibleRole::RadioButton,
            AccessibleRole::Checkbox,
        ] {
            let found = window
                .root_element()
                .query_descendants()
                .match_predicate(move |element| element.accessible_role() == Some(role))
                .find_all();
            for element in found {
                let (at, size) = (element.absolute_position(), element.size());
                let label = element.accessible_label().unwrap_or_default();
                assert!(
                    at.x >= 0.0 && at.x + size.width <= 760.0 && at.y + size.height <= 520.0,
                    "{label} in {lang:?} at {scale} %: {at:?} {size:?}"
                );
                seen += 1;
            }
        }
        // The two rows of ways, the kinds, and the buttons.
        assert!(seen >= 10, "{seen}");
    }
}

/// The window that finds duplicate files, `size` wide and high, with two folders to look in, a group of
/// two files of which one is to go, on the testing backend; and what it asks for.
fn dups_window(size: (f32, f32)) -> (DupsWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    let window = ui_bridge::new_dups_window().expect("DupsWindow builds");
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(size.0, size.1));
    window.set_folders(ModelRc::from([
        SharedString::from("/home/user/문서"),
        SharedString::from("/media/usb/사진"),
    ]));
    window.set_least("빈 파일 빼기".into());
    let row = |name: &str, going| DupsRow {
        name: name.into(),
        icon: "image".into(),
        going,
        place: "/home/user/문서".into(),
        time: "2026-12-20 15:30".into(),
        size: "51 KB".into(),
        spoken: "/home/user/문서, 2026-12-20 15:30, 51 KB".into(),
        ..DupsRow::default()
    };
    window.set_rows(ModelRc::from([
        DupsRow {
            head: true,
            name: "2개 · 하나에 51 KB · 51 KB 줄일 수 있음".into(),
            going: 2,
            ..DupsRow::default()
        },
        row("바다.jpg", 0),
        DupsRow {
            names: "다른 이름 1개".into(),
            ..row("바다 사본.jpg", 1)
        },
    ]));
    window.set_current(1);
    window.set_foot("1개 고름 · 51 KB".into());
    window.set_can_change(true);
    window.set_can_find(true);
    window.set_can_pick(true);
    window.set_can_act(true);
    window.set_can_link(true);
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_by_chosen(move |which| record.note(format!("by {which}")));
    let record = calls.clone();
    window.on_folder_removed(move |which| record.note(format!("removed {which}")));
    let record = calls.clone();
    window.on_key(move |text, ctrl, shift, _, _| {
        record.note(format!("key {text:?} {ctrl} {shift}"));
        true
    });
    let record = calls.clone();
    window.on_row_pressed(move |line, box_too| record.note(format!("pressed {line} {box_too}")));
    let record = calls.clone();
    window.on_row_opened(move |line| record.note(format!("opened {line}")));
    let record = calls.clone();
    window.on_menu_asked(move |what, line, _, _| record.note(format!("menu {what:?} {line}")));
    let record = calls.clone();
    window.on_choice_made(move |which| record.note(format!("choice {which}")));
    let record = calls.clone();
    window.on_answered(move |yes| record.note(format!("answered {yes}")));
    let record = calls.clone();
    window.on_note_seen(move || record.note("seen"));
    window.show().expect("the window shows");
    settle();
    calls.take();
    (window, calls)
}

/// Presses `key` alone in the window of the duplicates, and what it asked for then.
fn pressed_in_dups(window: &DupsWindow, calls: &Calls, key: Key) -> Vec<String> {
    let text = SharedString::from(special(key));
    let own = window.window();
    own.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    own.dispatch_event(WindowEvent::KeyReleased { text });
    settle();
    calls.take()
}

#[test]
fn the_keys_go_round_the_window_that_finds_duplicates() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let press = |key| pressed_in_dups(&window, &calls, key);
    // The search has them first.
    assert_eq!(press(Key::Return), ["Find"]);
    press(Key::Tab);
    assert_eq!(press(Key::Space), ["menu Pick -1"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["menu Move -1"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["Link"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["Trash"]);
    // Then the table, whose keys Rust knows.
    press(Key::Tab);
    assert!(press(Key::Delete)[0].starts_with("key"));
    press(Key::Tab);
    // A folder goes from the list, and no file goes anywhere.
    assert_eq!(press(Key::Delete), ["removed 0"]);
    press(Key::RightArrow);
    assert_eq!(press(Key::Space), ["removed 1"]);
    press(Key::Tab);
    assert_eq!(press(Key::Delete), Vec::<String>::new());
    assert_eq!(press(Key::Return), ["menu Add -1"]);
    press(Key::Tab);
    assert_eq!(press(Key::RightArrow), ["by 1"]);
    assert_eq!(press(Key::LeftArrow), ["by 2"]);
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["menu Least -1"]);
    press(Key::Tab);
    assert_eq!(press(Key::Space), ["Everything"]);
    // An arrow leads to the table, whose key it is.
    assert!(press(Key::DownArrow)[0].starts_with("key"));
    assert!(press(Key::Return)[0].starts_with("key"));
    // Without folders their list is passed over.
    window.set_folders(ModelRc::default());
    press(Key::Tab);
    assert_eq!(press(Key::Return), ["menu Add -1"]);
}

#[test]
fn a_screen_reader_learns_what_the_duplicates_are() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let one = |label: &str, role| {
        let found = labelled_in(&window, label, role);
        assert_eq!(found.len(), 1, "{label}");
        found.into_iter().next().expect("one")
    };
    // The window has the focus itself: what the keys are on is said by what has it.
    let said = || {
        let found = ElementHandle::find_by_element_id(&window, "DupsWindow::keys-of-window");
        let keys = found.into_iter().next().expect("what has the keys");
        keys.accessible_label().unwrap_or_default().to_string()
    };
    assert_eq!(said(), "찾기");
    let row = one("바다 사본.jpg", AccessibleRole::ListItem);
    assert_eq!(row.accessible_checked(), Some(true));
    let says = row.accessible_description().unwrap_or_default();
    assert!(says.starts_with("/home/user/문서"), "{says}");
    row.invoke_accessible_default_action();
    assert_eq!(calls.take(), ["pressed 2 true"]);
    for (label, asks) in [
        ("내용", "by 0"),
        ("이름과 크기", "by 1"),
        ("이름만", "by 2"),
    ] {
        one(label, AccessibleRole::RadioButton).invoke_accessible_default_action();
        assert_eq!(calls.take(), [asks]);
    }
    for (label, asks) in [
        ("찾기", "Find"),
        ("하드 링크로…", "Link"),
        ("휴지통으로", "Trash"),
        ("파일 크기: 빈 파일 빼기", "menu Least -1"),
    ] {
        one(label, AccessibleRole::Button).invoke_accessible_default_action();
        assert_eq!(calls.take(), [asks]);
    }
    // The keys went to the row that was pressed.
    assert_eq!(said(), "바다.jpg");
    let mut names = Vec::new();
    for _ in 0..10 {
        pressed_in_dups(&window, &calls, Key::Tab);
        names.push(said());
    }
    assert_eq!(
        names,
        [
            "목록에서 빼기: /home/user/문서",
            "폴더 더하기",
            "같은 것으로 볼 기준: 내용",
            "파일 크기: 빈 파일 빼기",
            "시스템 폴더와 프로그램 안도 찾기",
            "찾기",
            "자동으로 고르기",
            "옮기기…",
            "하드 링크로…",
            "휴지통으로",
        ]
    );
    // While something goes on, the button stops it, and nothing else can be chosen.
    window.set_busy(true);
    window.set_can_stop(true);
    window.set_can_change(false);
    window.set_can_act(false);
    one("중지", AccessibleRole::Button).invoke_accessible_default_action();
    assert_eq!(calls.take(), ["Stop"]);
    for (label, role) in [
        ("이름만", AccessibleRole::RadioButton),
        ("폴더 더하기", AccessibleRole::Button),
        ("휴지통으로", AccessibleRole::Button),
        ("시스템 폴더와 프로그램 안도 찾기", AccessibleRole::Checkbox),
    ] {
        let off = one(label, role);
        off.invoke_accessible_default_action();
        assert_eq!(
            (off.accessible_enabled(), calls.take()),
            (Some(false), Vec::new()),
            "{label}"
        );
    }
}

#[test]
fn the_pointer_chooses_and_asks_in_the_duplicates() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let own = window.window();
    let click = |(x, y): (f32, f32), button| {
        let position = LogicalPosition::new(x, y);
        own.dispatch_event(WindowEvent::PointerMoved { position });
        own.dispatch_event(WindowEvent::PointerPressed { position, button });
        own.dispatch_event(WindowEvent::PointerReleased { position, button });
        settle();
        calls.take()
    };
    let left = slint::platform::PointerEventButton::Left;
    let right = slint::platform::PointerEventButton::Right;
    let rows = labelled_in(&window, "바다.jpg", AccessibleRole::ListItem);
    // The table's own, not what says where the keys are.
    let row = rows
        .iter()
        .find(|row| row.size().width > 1.0)
        .expect("the row");
    let at = middle(row);
    assert_eq!(click(at, left), ["pressed 1 false"]);
    assert_eq!(click(at, left), ["pressed 1 false", "opened 1"]);
    assert_eq!(click(at, right), ["menu Line 1"]);
    let box_at = (row.absolute_position().x + 18.0, at.1);
    assert_eq!(click(box_at, left), ["pressed 1 true"]);
    // A line of a menu, which closes with it.
    let choice = |title: &str| DupsChoice {
        title: title.into(),
        keys: SharedString::default(),
    };
    window.set_choices(ModelRc::from([choice("고르기"), choice("패널에서 보기")]));
    window.invoke_show_menu(300.0, 300.0);
    settle();
    let shown = || labelled_in(&window, "패널에서 보기", AccessibleRole::ListItem);
    // Where a line is, is told from the corner of the menu.
    let (x, y) = middle(&shown()[0]);
    assert_eq!(click((300.0 + x, 300.0 + y), left), ["choice 1"]);
    assert_eq!(shown().len(), 0);
}

#[test]
fn the_menu_and_the_question_of_the_duplicates_take_the_keys() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let choice = |title: &str| DupsChoice {
        title: title.into(),
        keys: SharedString::default(),
    };
    window.set_choices(ModelRc::from([choice("고르기"), choice("패널에서 보기")]));
    window.invoke_focus_table();
    window.invoke_show_menu(40.0, 40.0);
    settle();
    let press = |key| pressed_in_dups(&window, &calls, key);
    assert_eq!(press(Key::DownArrow), Vec::<String>::new());
    assert_eq!(press(Key::Return), ["choice 1"]);
    // It closed, and the table has the keys again.
    assert!(press(Key::DownArrow)[0].starts_with("key"));
    window.set_question(ConfirmView {
        serial: 1,
        title: "2개(1 MB)를 휴지통으로 보낼까요?".into(),
        message: "묶음마다 하나는 남습니다.".into(),
        ok_text: "휴지통으로 보내기".into(),
        ..ConfirmView::default()
    });
    window.set_asks(true);
    settle();
    calls.take();
    assert_eq!(press(Key::Escape), ["answered false"]);
    assert_eq!(press(Key::Return), ["answered true"]);
    window.set_asks(false);
    settle();
    assert!(press(Key::DownArrow)[0].starts_with("key"));
}

/// What has the keys in the window of the duplicates: its name, and what is said of it.
fn on_keys_of_dups(window: &DupsWindow) -> (String, String) {
    let found = ElementHandle::find_by_element_id(window, "DupsWindow::keys-of-window");
    let keys = found.into_iter().next().expect("what has the keys");
    let text = |text: Option<SharedString>| text.unwrap_or_default().to_string();
    (
        text(keys.accessible_label()),
        text(keys.accessible_description()),
    )
}

#[test]
fn the_folder_the_keys_are_on_shows() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let folders = (1..=6).map(|n| SharedString::from(format!("/home/user/f{n}")));
    window.set_folders(ModelRc::new(slint::VecModel::from_iter(folders)));
    window.invoke_focus_table();
    settle();
    let shows = |n: usize| {
        let label = format!("/home/user/f{n}");
        let rows = labelled_in(&window, &label, AccessibleRole::ListItem);
        rows.iter().any(|row| {
            let (y, height) = (row.absolute_position().y, row.size().height);
            // The list has room for three of them.
            y >= 16.0 && y + height <= 16.0 + 3.0 * height + 10.0
        })
    };
    assert!(shows(1) && !shows(5));
    pressed_in_dups(&window, &calls, Key::Tab);
    for _ in 0..4 {
        pressed_in_dups(&window, &calls, Key::RightArrow);
    }
    assert!(shows(5) && !shows(1));
    assert_eq!(pressed_in_dups(&window, &calls, Key::Space), ["removed 4"]);
    // Round to the first again.
    for _ in 0..2 {
        pressed_in_dups(&window, &calls, Key::RightArrow);
    }
    assert!(shows(1) && !shows(5));
}

/// The list stays the same one when the last folder goes from it.
#[test]
fn the_keys_leave_a_list_of_folders_that_is_empty() {
    let (window, calls) = dups_window((1100.0, 720.0));
    let model = Rc::new(slint::VecModel::from(vec![SharedString::from("/a")]));
    window.set_folders(ModelRc::from(Rc::clone(&model)));
    window.invoke_focus_table();
    settle();
    pressed_in_dups(&window, &calls, Key::Tab);
    assert_eq!(on_keys_of_dups(&window).0, "목록에서 빼기: /a");
    model.set_vec(Vec::new());
    settle();
    assert_eq!(on_keys_of_dups(&window).0, "폴더 더하기");
}

/// What was not looked at, and why, is there without a pointer too, while it is.
#[test]
fn the_keys_reach_what_was_not_looked_at() {
    let (window, calls) = dups_window((1100.0, 720.0));
    window.set_missed("읽지 못한 폴더 1개".into());
    window.set_missed_some("/home/user/비밀: 권한이 없습니다".into());
    settle();
    let shown = || {
        let texts = window.root_element().query_descendants().find_all();
        let height = |element: &ElementHandle| {
            let id = element.id().unwrap_or_default();
            (id == "DupsWindow::missed-lines").then(|| element.size().height)
        };
        texts.iter().filter_map(height).fold(0.0, f32::max)
    };
    assert!(shown() < 1.0);
    for _ in 0..5 {
        pressed_in_dups(&window, &calls, Key::Tab);
    }
    assert_eq!(
        on_keys_of_dups(&window),
        (
            "읽지 못한 폴더 1개".to_owned(),
            "/home/user/비밀: 권한이 없습니다".to_owned()
        )
    );
    assert!(shown() > 10.0);
    // A job shows how far it is in that place.
    window.set_job_part(0.5);
    settle();
    assert_eq!(on_keys_of_dups(&window).0, "바다.jpg");
    assert!(shown() < 1.0);
}

/// Beside the title of a line of a menu is what tells it from another one: a folder's place, or a key.
#[test]
fn a_screen_reader_learns_what_is_beside_a_line_of_a_menu() {
    let (window, _calls) = dups_window((1100.0, 720.0));
    window.set_keys(DupsKeys {
        find: "F5".into(),
        trash: "Delete".into(),
    });
    let line = |place: &str| DupsChoice {
        title: "사진".into(),
        keys: place.into(),
    };
    window.set_choices(ModelRc::from([line("/home/user"), line("/media/usb")]));
    window.invoke_show_menu(300.0, 300.0);
    settle();
    let says = || {
        let keys = ElementHandle::find_by_element_id(&window, "DupsWindow::list-keys");
        let keys = keys.into_iter().next().expect("the menu's keys");
        keys.accessible_description().unwrap_or_default()
    };
    assert_eq!(says(), "/home/user");
    let own = window.window();
    let text = SharedString::from(special(Key::DownArrow));
    own.dispatch_event(WindowEvent::KeyPressed { text });
    settle();
    assert_eq!(says(), "/media/usb");
    // The buttons say their keys, as those of the comparison do.
    for (label, keys) in [("찾기", "F5"), ("휴지통으로", "Delete")] {
        let button = &labelled_in(&window, label, AccessibleRole::Button)[0];
        assert_eq!(button.accessible_description().unwrap_or_default(), keys);
    }
}

/// How much there is to free is told whole, and what was not looked at gives way: it has a hint.
#[test]
fn the_sum_of_the_duplicates_is_whole() {
    let (window, _calls) = dups_window((760.0, 520.0));
    ui_bridge::speak_in(&window, &Localizer::new(Lang::En));
    window.set_font_scale(130);
    window.set_foot("1,234 groups, 3,456 files · 12.3 GB to free".into());
    window
        .set_missed("3 folders couldn't be read · 1,200 online-only files weren't compared".into());
    let wide = |label: &str, width: f32| {
        window.window().set_size(LogicalSize::new(width, 520.0));
        settle();
        let found = labelled_in(&window, label, AccessibleRole::Text);
        assert_eq!(found.len(), 1, "{label}");
        (
            found[0].size().width,
            found[0].absolute_position().x + found[0].size().width,
        )
    };
    let sum = window.get_foot();
    let missed = window.get_missed();
    let whole = wide(&sum, 2000.0).0;
    assert!(whole > 300.0);
    assert!(wide(&sum, 760.0).0 + 0.5 >= whole);
    let (left, end) = wide(&missed, 760.0);
    assert!(left > 100.0 && end <= 760.0, "{left} {end}");
}

/// In the smallest window, with the largest text, in the language with the longer words, every way and
/// every button is whole; and the preview has its place where there is room for it.
#[test]
fn the_window_that_finds_duplicates_fits_where_it_is_smallest() {
    let (window, _calls) = dups_window((760.0, 520.0));
    assert!(!window.get_roomy());
    for (lang, scale) in [(Lang::Ko, 100), (Lang::Ko, 130), (Lang::En, 130)] {
        let words = Localizer::new(lang);
        ui_bridge::speak_in(&window, &words);
        window.set_least(
            if lang == Lang::En {
                "100 MB or larger"
            } else {
                "100 MB 이상만"
            }
            .into(),
        );
        window.set_font_scale(scale);
        // How wide each is where there is room for all.
        let widths = |width: f32| {
            window.window().set_size(LogicalSize::new(width, 520.0));
            settle();
            let buttons = window
                .root_element()
                .query_descendants()
                .match_accessible_role(AccessibleRole::Button)
                .find_all();
            let width = |button: ElementHandle| {
                let label = button.accessible_label().unwrap_or_default();
                (label, button.size().width)
            };
            buttons.into_iter().map(width).collect::<Vec<_>>()
        };
        let whole = widths(2000.0);
        for ((label, width), (_, wanted)) in widths(760.0).into_iter().zip(whole) {
            assert!(
                width + 0.5 >= wanted,
                "{label} in {lang:?} at {scale} %: {width} of {wanted}"
            );
        }
        let mut seen = 0;
        for role in [
            AccessibleRole::Button,
            AccessibleRole::RadioButton,
            AccessibleRole::Checkbox,
        ] {
            let found = window
                .root_element()
                .query_descendants()
                .match_predicate(move |element| element.accessible_role() == Some(role))
                .find_all();
            for element in found {
                let (at, size) = (element.absolute_position(), element.size());
                let label = element.accessible_label().unwrap_or_default();
                assert!(
                    at.x >= 0.0 && at.x + size.width <= 760.0 && at.y + size.height <= 520.0,
                    "{label} in {lang:?} at {scale} %: {at:?} {size:?}"
                );
                seen += 1;
            }
        }
        // The folders, the terms, the search, and what is done.
        assert!(seen >= 10, "{seen}");
        // There is still a table to choose from.
        assert!(
            window.get_page() >= 3,
            "{} in {lang:?} at {scale} %",
            window.get_page()
        );
    }
    window.window().set_size(LogicalSize::new(1100.0, 720.0));
    settle();
    assert!(window.get_roomy());
}

/// A tile of the picture of 디스크 사용량, at a place of it.
fn usage_tile(line: i32, name: &str, (x, y, width, height): (f32, f32, f32, f32)) -> UsageTile {
    UsageTile {
        line,
        x,
        y,
        width,
        height,
        name: name.into(),
        icon: "folder".into(),
        size: "1.2 GB".into(),
        share: "40%".into(),
        kind: 2,
        kind_name: "동영상".into(),
        folder: line == 0,
        tip: format!("{name} 1.2 GB").into(),
    }
}

/// The window of 디스크 사용량, `size` wide and high, with a folder of a folder, a file and what is left; and
/// what it asks for.
fn usage_window(size: (f32, f32)) -> (UsageWindow, Calls) {
    i_slint_backend_testing::init_no_event_loop();
    filled_usage_window(size)
}

/// That window on the platform that is there.
fn filled_usage_window(size: (f32, f32)) -> (UsageWindow, Calls) {
    let window = ui_bridge::new_usage_window().expect("UsageWindow builds");
    ui_bridge::follow_theme(&window);
    window.window().set_size(LogicalSize::new(size.0, size.1));
    window.set_way(ModelRc::from(
        ["disk", "home", "영상"].map(SharedString::from),
    ));
    let row = |name: &str, folder| UsageRow {
        name: name.into(),
        icon: "folder".into(),
        size: "1.2 GB".into(),
        share: "40%".into(),
        part: 0.4,
        kind: 2,
        kind_name: "동영상".into(),
        folder,
        spoken: format!("{name}, 1.2 GB").into(),
        ..UsageRow::default()
    };
    window.set_rows(ModelRc::from([
        row("여행", true),
        row("바다.mp4", false),
        UsageRow {
            rest: true,
            name: "그 밖 3개".into(),
            size: "2 KB".into(),
            spoken: "그 밖 3개".into(),
            ..UsageRow::default()
        },
    ]));
    window.set_tiles(ModelRc::from([
        usage_tile(0, "여행", (0.0, 0.0, 200.0, 200.0)),
        usage_tile(1, "바다.mp4", (200.0, 0.0, 100.0, 200.0)),
        usage_tile(-1, "그 밖 3개", (0.0, 200.0, 40.0, 20.0)),
    ]));
    window.set_legend(ModelRc::from([UsageKind {
        kind: 2,
        name: "동영상".into(),
    }]));
    window.set_current(0);
    window.set_can_up(true);
    window.set_sum("3 GB · 파일 1,234개, 폴더 56개".into());
    window.set_show_title("패널에서 보기".into());
    window.set_keys(UsageKeys {
        up: "Alt+↑".into(),
        again: "F5".into(),
        show: "Ctrl+Enter".into(),
    });
    let calls = Calls::default();
    let record = calls.clone();
    window.on_act(move |what| record.note(format!("{what:?}")));
    let record = calls.clone();
    window.on_way_chosen(move |which| record.note(format!("way {which}")));
    let record = calls.clone();
    window.on_key(move |text, _, _, _, _| {
        record.note(format!("key {text:?}"));
        true
    });
    let record = calls.clone();
    window.on_tile_pressed(move |line| record.note(format!("tile {line}")));
    let record = calls.clone();
    window.on_row_pressed(move |line| record.note(format!("row {line}")));
    let record = calls.clone();
    window.on_row_opened(move |line| record.note(format!("opened {line}")));
    let record = calls.clone();
    window.on_menu_asked(move |line, _, _| record.note(format!("menu {line}")));
    let record = calls.clone();
    window.on_room_changed(move || record.note("room"));
    window.show().expect("the window shows");
    settle();
    calls.take();
    (window, calls)
}

/// Draws its window into memory, as the app does where there is no graphics card. The platform of the other
/// tests knows where everything is, and nothing of its colors.
struct InMemory(Rc<MinimalSoftwareWindow>);

impl Platform for InMemory {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(Rc::clone(&self.0) as Rc<dyn WindowAdapter>)
    }

    /// The time that the tests let pass.
    fn duration_since_start(&self) -> std::time::Duration {
        std::time::Duration::from_millis(i_slint_core::animations::current_tick().0)
    }
}

/// How strong the colors of the kinds may be is worked out for the panel, and for what is under the pointer
/// over that (`theme::kinds`): the tiles have these grounds, and not the window behind them, in a theme too
/// where the color under the pointer is seen through.
#[test]
fn a_tile_keeps_its_ground_under_the_pointer() {
    const SIZE: (u16, u16) = (1100, 720);
    let drawn = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let platform = Box::new(InMemory(Rc::clone(&drawn)));
    slint::platform::set_platform(platform).expect("a thread of its own");
    let (window, _calls) = filled_usage_window((SIZE.0.into(), SIZE.1.into()));
    // The one for the rest has neither the color of a kind nor, as small as it is, a text.
    let (x, y) = middle(&shown_tiles(&window)[2]);
    let position = LogicalPosition::new(x, y);
    let color = || {
        settle();
        let (width, height) = (usize::from(SIZE.0), usize::from(SIZE.1));
        let mut pixels = vec![slint::Rgb8Pixel::default(); width * height];
        drawn.request_redraw();
        let is_drawn = drawn.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
        assert!(is_drawn);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a place in the window"
        )]
        let at = pixels[y as usize * width + x as usize];
        [at.r, at.g, at.b]
    };
    for theme in [
        theme::Builtin::Dark,
        theme::Builtin::Dawn,
        theme::Builtin::Aurora,
    ] {
        let tokens = theme.tokens();
        ui_bridge::show_theme(&window, &tokens);
        let is_near = |seen: [u8; 3], should: theme::Rgba| {
            let should = [should.red, should.green, should.blue];
            let mut both = seen.iter().zip(should);
            both.all(|(one, other)| one.abs_diff(other) <= 2)
        };
        let (panel, raised) = (tokens.color.panel, tokens.color.raised);
        window.window().dispatch_event(WindowEvent::PointerExited);
        let seen = color();
        assert!(is_near(seen, panel), "{theme:?}: {seen:?}");
        let own = window.window();
        own.dispatch_event(WindowEvent::PointerMoved { position });
        let seen = color();
        let over = raised.over(panel, f32::from(raised.alpha) / 255.0);
        assert!(is_near(seen, over), "{theme:?}: {seen:?}, not {over:?}");
    }
}

/// A window of `SentText` alone, which belongs to several screens.
mod sent_text {
    slint::slint! {
        import { SentText, SentLine } from "../ui/ai-parts.slint";

        export { SentLine }

        export component SentWindow inherits Window {
            in property <[string]> head;
            in property <[SentLine]> lines;
            out property <int> cells: sent.cells;
            callback flipped(block: int);

            forward-focus: keys;

            keys := FocusScope {
                key-pressed(event) => {
                    return sent.take-key(event) ? accept : reject;
                }

                sent := SentText {
                    width: 100%;
                    height: 100%;
                    head: root.head;
                    lines: root.lines;
                    focused: true;
                    flipped(block) => {
                        root.flipped(block);
                    }
                }
            }
        }
    }
}

/// A veil that says every long text twice: one errand has fewer letters than its list is to hold.
#[derive(Debug)]
struct Twice;

impl rf_ai::Veil for Twice {
    fn cover(&mut self, text: &str) -> rf_ai::Covered {
        let times = if text.len() > 1_000 { 2 } else { 1 };
        rf_ai::Covered {
            text: text.repeat(times),
            spots: Vec::new(),
        }
    }

    fn spare(&mut self, _: u32) -> bool {
        false
    }

    fn settle(&mut self, _: u32) {}

    fn lift(&self, _: &str, _: bool) -> rf_ai::Lifted {
        rf_ai::Lifted::default()
    }

    fn found(&self) -> rf_ai::Finds {
        rf_ai::Finds::default()
    }
}

/// A question about two files, whose second one shows `letters` letters to the company and ends with `끝!`.
fn asks_about(letters: usize) -> rf_ai::Outgoing {
    use rf_ai::question::{Language, Source, Task, Wish};
    use rf_ai::{Errand, Grade, To, prepare};

    let text = "오늘 3학년 2반 학생들과 한 과학 실험, 그리고 a few words. ".repeat(letters / 40);
    let text: String = text
        .chars()
        .take(letters / 2 - 2)
        .chain("끝!".chars())
        .collect();
    let file = |name: &str, text: &str| Source {
        name: name.to_owned(),
        about: "TXT".to_owned(),
        text: text.to_owned(),
        is_cut: false,
    };
    let wish = Wish {
        task: Task::Free("무슨 실험이었나요?".to_owned()),
        files: vec![file("첫째.txt", "짧은 글"), file("둘째.txt", &text)],
        language: Language::Korean,
    };
    let to = To {
        service: Service::Claude,
        grade: Grade::Good,
        spare: false,
        is_free: false,
    };
    prepare(&Errand::Question(wish), to, &mut Twice).expect("it may go")
}

/// 150,000 letters, as many as the contents of 50 files to name have, in the list that shows what goes out:
/// the keys go to its end and the last letter shows. The list asks only for the lines in sight, and so each
/// step takes as long as with a short text. (How long is told, and not checked: a busy machine is slow.)
#[test]
fn what_goes_out_shows_to_its_last_letter() {
    use std::time::{Duration, Instant};

    use rf_ui::ai::lines::Sent;
    use sent_text::{SentLine, SentWindow};

    const SIZE: (u16, u16) = (700, 500);
    let drawn = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let platform = Box::new(InMemory(Rc::clone(&drawn)));
    slint::platform::set_platform(platform).expect("a thread of its own");
    let window = SentWindow::new().expect("a window");
    let size = LogicalSize::new(SIZE.0.into(), SIZE.1.into());
    window.window().set_size(size);
    window.show().expect("the window shows");
    settle();

    let asked = Calls::default();
    let (width, height) = (usize::from(SIZE.0), usize::from(SIZE.1));
    let mut pixels = vec![slint::Rgb8Pixel::default(); width * height];
    // What the list asks for with `key`, and how many colors the last line in sight has (one has no text);
    // and how long the key and the drawing took.
    let mut step = |key: Option<Key>, slowest: &mut (Duration, Duration)| {
        asked.take();
        let since = Instant::now();
        if let Some(key) = key {
            let text = SharedString::from(special(key));
            let own = window.window();
            own.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            own.dispatch_event(WindowEvent::KeyReleased { text });
        }
        settle();
        slowest.0 = slowest.0.max(since.elapsed());
        let since = Instant::now();
        drawn.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
        slowest.1 = slowest.1.max(since.elapsed());
        let lines = asked.take();
        assert!(lines.len() < 400, "{key:?}: {} lines", lines.len());
        let last = pixels[(height - 16) * width..(height - 6) * width].chunks(width);
        let colors: std::collections::HashSet<_> = last
            .flat_map(|row| &row[10..width - 30])
            .map(|at| (at.r, at.g, at.b))
            .collect();
        (lines, colors.len())
    };

    // (The short one is long enough to scroll.)
    for (letters, least) in [(6_000, 40), (150_000, 1_000)] {
        let out = asks_about(letters);
        let cells = usize::try_from(window.get_cells()).expect("some cells");
        let lines = Rc::new(ui_bridge::SentLines::new(Sent::new(&out, cells)));
        let record = asked.clone();
        let shown = slint::MapModel::new(Rc::clone(&lines), move |line: rf_ui::SentLine| {
            record.note(line.text.as_str());
            SentLine {
                file: line.file,
                text: line.text,
                letters: line.letters,
                open: line.open,
                block: line.block,
            }
        });
        window.set_head(ui_bridge::ai_send_head(&out));
        window.set_lines(ModelRc::new(shown));
        window.on_flipped(move |block| lines.flip(block));

        let mut opening = (Duration::ZERO, Duration::ZERO);
        step(None, &mut opening);
        // Two files: each is folded at first. The sentence comes before them.
        let count = window.get_lines().row_count();
        assert!(count < 20, "{count}");
        step(Some(Key::End), &mut opening);
        step(Some(Key::Return), &mut opening);
        let count = window.get_lines().row_count();
        assert!(count > least, "{count} lines");
        let last = window.get_lines().row_data(count - 1).expect("a line").text;
        assert!(last.ends_with("끝!"), "{last}");
        let mut moving = (Duration::ZERO, Duration::ZERO);
        let (lines, _) = step(Some(Key::PageDown), &mut moving);
        assert!(!lines.iter().any(|line| last == line.as_str()));
        for _ in 0..40 {
            step(Some(Key::PageDown), &mut moving);
        }
        let (lines, colors) = step(Some(Key::End), &mut moving);
        assert!(lines.iter().any(|line| last == line.as_str()) || letters < 10_000);
        assert!(colors > 2, "the last line has its letters");
        step(Some(Key::UpArrow), &mut moving);
        step(Some(Key::Home), &mut moving);
        println!("{letters} letters, {count} lines: opening {opening:?}, moving {moving:?}");
    }
}

/// The tiles of the picture, as they show.
fn shown_tiles(window: &UsageWindow) -> Vec<ElementHandle> {
    window
        .root_element()
        .query_descendants()
        .match_inherits("TileView")
        .find_all()
}

/// A click at `at`, and what was asked for then.
fn click_in_usage(
    window: &UsageWindow,
    calls: &Calls,
    (x, y): (f32, f32),
    button: slint::platform::PointerEventButton,
) -> Vec<String> {
    let own = window.window();
    let position = LogicalPosition::new(x, y);
    own.dispatch_event(WindowEvent::PointerMoved { position });
    own.dispatch_event(WindowEvent::PointerPressed { position, button });
    own.dispatch_event(WindowEvent::PointerReleased { position, button });
    settle();
    calls.take()
}

fn pass(milliseconds: u64) {
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(milliseconds));
    settle();
}

#[test]
fn the_pointer_goes_into_the_tiles_of_what_takes_the_room() {
    let (window, calls) = usage_window((1100.0, 720.0));
    let left = slint::platform::PointerEventButton::Left;
    let right = slint::platform::PointerEventButton::Right;
    let click = |at, button| click_in_usage(&window, &calls, at, button);
    let tiles: Vec<_> = shown_tiles(&window).iter().map(middle).collect();
    assert_eq!(click(tiles[0], left), ["tile 0"]);
    assert_eq!(click(tiles[1], left), ["tile 1"]);
    assert_eq!(click(tiles[1], right), ["menu 1"]);
    // What has no tile of its own cannot be entered, nor chosen.
    assert_eq!(click(tiles[2], left), Vec::<String>::new());
    assert_eq!(click(tiles[2], right), Vec::<String>::new());
    // The second click of two was meant for the folder that is not there any more.
    window.invoke_come(0.0, 0.0, 200.0, 200.0, false);
    assert_eq!(click(tiles[0], left), Vec::<String>::new());
    pass(450);
    assert_eq!(click(tiles[0], left), ["tile 0"]);

    let row = |label: &str| {
        let rows = labelled_in(&window, label, AccessibleRole::ListItem);
        let own = rows.iter().find(|row| row.size().width > 1.0);
        middle(own.expect("the row"))
    };
    assert_eq!(click(row("바다.mp4, 1.2 GB"), left), ["row 1"]);
    assert_eq!(
        click(row("바다.mp4, 1.2 GB"), left),
        ["row 1", "opened 1"],
        "a double click"
    );
    assert_eq!(click(row("여행, 1.2 GB"), right), ["menu 0"]);
    assert_eq!(click(row("그 밖 3개"), left), Vec::<String>::new());
    let crumb = &labelled_in(&window, "home", AccessibleRole::Button)[0];
    assert_eq!(click(middle(crumb), left), ["way 1"]);
    // The one that shows leads nowhere.
    let last = &labelled_in(&window, "영상", AccessibleRole::Button)[0];
    assert_eq!(last.accessible_enabled(), Some(false));
    assert_eq!(click(middle(last), left), Vec::<String>::new());
}

/// The picture grows out of the tile that was entered, and nothing moves for who does not want it to.
#[test]
fn the_tiles_move_only_when_they_may() {
    let (window, _calls) = usage_window((1100.0, 720.0));
    let places = || {
        let tiles = shown_tiles(&window);
        let place = |tile: &ElementHandle| {
            let (at, size) = (tile.absolute_position(), tile.size());
            [at.x, at.y, size.width, size.height]
        };
        tiles.iter().map(place).collect::<Vec<_>>()
    };
    let still = places();
    window.invoke_come(300.0, 300.0, 60.0, 60.0, false);
    assert_eq!(places(), still);
    window.invoke_come(300.0, 300.0, 60.0, 60.0, true);
    let moving = places();
    assert!(moving[0][2] < still[0][2] && moving[0][0] > still[0][0]);
    pass(300);
    assert_eq!(places(), still);
}

/// A tile says what it has room for, and all of it under the pointer.
#[test]
fn a_tile_without_room_has_no_name() {
    let (window, _calls) = usage_window((1100.0, 720.0));
    let says = |width: f32, height: f32| {
        let tile = usage_tile(1, "바다.mp4", (0.0, 0.0, width, height));
        window.set_tiles(ModelRc::from([tile]));
        settle();
        let tile = shown_tiles(&window).remove(0);
        let parts = tile.query_descendants().find_all();
        let has = |id: &str| {
            let id = format!("TileView::{id}");
            let is_it = |part: &ElementHandle| part.id().is_some_and(|it| it == id);
            parts.iter().any(is_it)
        };
        // Where the letters of the system are wide, the size shows without its share.
        let has_size = has("size-text") || has("bare-text");
        [has("name-text"), has_size, has("kind-text")]
    };
    assert_eq!(says(55.0, 200.0), [false, false, false]);
    assert_eq!(says(200.0, 33.0), [false, false, false]);
    assert_eq!(says(60.0, 36.0), [true, false, false]);
    assert_eq!(says(90.0, 90.0), [true, true, false]);
    assert_eq!(says(240.0, 200.0), [true, true, true]);
    window.set_font_scale(130);
    assert_eq!(says(200.0, 34.0), [true, false, false]);
}

#[test]
fn the_keys_go_round_the_window_of_what_takes_the_room() {
    let (window, calls) = usage_window((1100.0, 720.0));
    let press = |key: Key| {
        let text = SharedString::from(special(key));
        let own = window.window();
        own.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        own.dispatch_event(WindowEvent::KeyReleased { text });
        settle();
        calls.take()
    };
    let said = || {
        let found = ElementHandle::find_by_element_id(&window, "UsageWindow::keys-of-window");
        let keys = found.into_iter().next().expect("what has the keys");
        keys.accessible_label().unwrap_or_default().to_string()
    };
    // The list has them first, and Rust knows its keys.
    assert_eq!(said(), "여행, 1.2 GB");
    assert!(press(Key::Return)[0].starts_with("key"));
    press(Key::Tab);
    assert_eq!(said(), "home", "the folder above is the nearest");
    press(Key::LeftArrow);
    assert_eq!(press(Key::Return), ["way 0"]);
    press(Key::RightArrow);
    assert_eq!(press(Key::Space), ["way 1"]);
    press(Key::Tab);
    assert_eq!(
        (said(), press(Key::Return)),
        ("다시 계산".to_owned(), vec!["Again".to_owned()])
    );
    window.set_busy(true);
    assert_eq!(
        (said(), press(Key::Return)),
        ("중지".to_owned(), vec!["Stop".to_owned()])
    );
    window.set_busy(false);
    press(Key::Tab);
    assert_eq!(
        (said(), press(Key::Return)),
        ("패널에서 보기".to_owned(), vec!["Show".to_owned()])
    );
    // An arrow leads to the list, whose key it is.
    assert!(press(Key::DownArrow)[0].starts_with("key"));
    assert_eq!(said(), "여행, 1.2 GB");
    // Where nothing is above, that place is passed over.
    window.set_way(ModelRc::from([SharedString::from("disk")]));
    press(Key::Tab);
    assert_eq!(said(), "다시 계산");
    // The menu of a line has the one thing that can be done with it.
    window.invoke_focus_list();
    window.invoke_show_menu(200.0, 200.0);
    settle();
    assert_eq!(press(Key::Return), ["Show"]);
    assert!(press(Key::DownArrow)[0].starts_with("key"), "it closed");
}

/// The list says all that the picture shows: a screen reader reads it once.
#[test]
fn a_screen_reader_reads_the_list_and_not_the_tiles() {
    let (window, calls) = usage_window((1100.0, 720.0));
    for tile in shown_tiles(&window) {
        let parts = tile.query_descendants().find_all();
        let read = |part: &ElementHandle| part.accessible_role() != Some(AccessibleRole::None);
        assert!(!read(&tile) && !parts.iter().any(read));
    }
    let rows = labelled_in(&window, "바다.mp4, 1.2 GB", AccessibleRole::ListItem);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].accessible_item_selected(), Some(false));
    rows[0].invoke_accessible_default_action();
    assert_eq!(calls.take(), ["opened 1"]);
    for (label, asks) in [
        ("home", "way 1"),
        ("다시 계산", "Again"),
        ("패널에서 보기", "Show"),
    ] {
        let found = labelled_in(&window, label, AccessibleRole::Button);
        assert_eq!(found.len(), 1, "{label}");
        found[0].invoke_accessible_default_action();
        assert_eq!(calls.take(), [asks]);
    }
    // No color says what nothing else says: the list has the kinds in words, and the legend the colors.
    assert_eq!(
        labelled_in(&window, "동영상", AccessibleRole::Text).len(),
        1
    );
}

/// In the smallest window, with the largest text, in both languages, the buttons are whole, and the picture
/// and the list both have room.
#[test]
fn the_line_of_the_rest_comes_with_the_one_before_it() {
    let (window, _calls) = usage_window((1100.0, 720.0));
    let row = |number: usize| UsageRow {
        rest: number == 40,
        name: format!("{number}").into(),
        spoken: format!("line {number}").into(),
        ..UsageRow::default()
    };
    window.set_rows(ModelRc::from(
        (0..=40).map(row).collect::<Vec<_>>().as_slice(),
    ));
    settle();
    let mut list = ElementHandle::find_by_element_id(&window, "UsageWindow::lines");
    let list = list.next().expect("the list");
    let end = list.absolute_position().y + list.size().height;
    let foot = |line: &str| {
        let found = labelled_in(&window, line, AccessibleRole::ListItem);
        let row = found.first().expect("it is made when it is in sight");
        row.absolute_position().y + row.size().height
    };
    window.invoke_show_line(39);
    settle();
    assert!((foot("line 40") - end).abs() < 1.0, "{end}");
    window.invoke_show_line(0);
    settle();
    window.invoke_show_line(20);
    settle();
    assert!((foot("line 20") - end).abs() < 1.0, "{end}");
}

#[test]
fn the_window_of_what_takes_the_room_fits_where_it_is_smallest() {
    let (window, _calls) = usage_window((760.0, 520.0));
    let long = "아주 긴 이름을 가진 폴더가 여러 겹으로 들어 있는 곳";
    window.set_way(ModelRc::from([long; 9].map(SharedString::from)));
    window.set_ended("세기를 중지했습니다. 그때까지 찾은 것만 보입니다.".into());
    for (lang, scale) in [
        (Lang::Ko, 100),
        (Lang::En, 100),
        (Lang::Ko, 130),
        (Lang::En, 130),
    ] {
        ui_bridge::speak_in(&window, &Localizer::new(lang));
        let korean = lang == Lang::Ko;
        window.set_show_title(
            if korean {
                "패널에서 보기"
            } else {
                "Show in Pane"
            }
            .into(),
        );
        window.set_note(
            if korean {
                "사용 중 412 GB 가운데 380 GB를 찾았습니다 · 읽지 못한 폴더 1,234개 · \
                 아직 내려받지 않아 뺀 폴더 12개 · 다른 드라이브라서 뺀 폴더 3개"
            } else {
                "Found 380 GB of the 412 GB in use · 1,234 folders couldn't be read · \
                 12 folders not downloaded yet were left out · 3 folders on other drives were left out"
            }
            .into(),
        );
        window.set_font_scale(scale);
        let kinds = if korean {
            [
                "폴더",
                "그림",
                "동영상",
                "소리",
                "문서",
                "코드",
                "압축 파일",
                "그 밖의 파일",
            ]
        } else {
            [
                "Folders",
                "Pictures",
                "Videos",
                "Sound",
                "Documents",
                "Code",
                "Archives",
                "Other files",
            ]
        };
        let entries = (0..).zip(kinds).map(|(kind, name)| UsageKind {
            kind,
            name: name.into(),
        });
        window.set_legend(ModelRc::from(entries.collect::<Vec<_>>().as_slice()));
        let names = if korean {
            ["다시 계산", "중지"]
        } else {
            ["Count Again", "Stop"]
        };
        for (busy, changed) in [(false, false), (false, true), (true, false)] {
            window.set_busy(busy);
            window.set_changed_since(changed);
            let whole = |width: f32| {
                window.window().set_size(LogicalSize::new(width, 520.0));
                settle();
                let show = window.get_show_title();
                let labels = [names[usize::from(busy)], show.as_str()];
                labels.map(|label| {
                    let found = labelled_in(&window, label, AccessibleRole::Button);
                    assert_eq!(found.len(), 1, "{label} in {lang:?}");
                    let (at, size) = (found[0].absolute_position(), found[0].size());
                    assert!(at.x >= 0.0 && at.x + size.width <= width, "{label} {at:?}");
                    assert!(at.y + size.height <= 520.0, "{label} {at:?}");
                    size.width
                })
            };
            let wanted = whole(2000.0);
            assert!(wanted.iter().all(|width| *width < 260.0), "{wanted:?}");
            for (width, wanted) in whole(760.0).into_iter().zip(wanted) {
                assert!(
                    width + 0.5 >= wanted,
                    "{lang:?} at {scale} %: {width} of {wanted}"
                );
            }
        }
        let (width, height) = (window.get_picture_width(), window.get_picture_height());
        assert!(
            width >= 340.0 && height >= 190.0 && window.get_page() >= 3,
            "{width} {height} {} in {lang:?} at {scale} %",
            window.get_page()
        );
        // All that the colors mean is to be read.
        let last = labelled_in(&window, kinds[7], AccessibleRole::Text);
        let end = |text: &ElementHandle| text.absolute_position().x + text.size().width;
        assert!(last.iter().map(end).all(|end| end <= 745.0), "{lang:?}");
    }
}
