//! Carries out the main window's [`AppState`] changes: Slint's callbacks, the loader's
//! tickets, the worker threads, the job engine, and what the screen shows.
//!
//! The [`Controller`] lives in a thread-local of the UI thread: Slint's callbacks reach it
//! there, and so do the results of worker threads, through [`post`], and the events and
//! questions of the job engine, through [`job_event`] and [`post_question`].
//!
//! It also keeps the [`Settings`] (module `persist`): it opens the tabs of the last run, shows the
//! theme chosen, and after a change writes them again on a worker thread, [`SAVE_DELAY`] later,
//! once for every change in that time; and a last time as the app ends.
//!
//! The system clipboard has a worker of its own (module `clipboard`), which carries out the
//! state's requests in order; while items the window cut are on the clipboard, the controller
//! asks it for the clipboard's change count every [`CLIPBOARD_POLL`], so that the dimming goes
//! once another app has put something else there.
//!
//! The properties window has two workers (module `properties`): the measure and the checksums.
//! Their news changes only the window, so it redraws the window alone, as the progress of a job
//! redraws the job panel alone.
//!
//! What the window asks of the system itself (연결 프로그램, a program run as administrator, a
//! terminal, the system's properties window) goes to a worker thread of its own each time
//! ([`open::shell`]): none of those calls needs the main thread, and some block until the user
//! closes a dialog.
//!
//! A drag of another app over the window (DND-05) is told by the system: where its pointer is,
//! the keys held, what it allows and what it carries. [`Controller::outside_over`],
//! [`Controller::outside_drop`] and [`Controller::outside_leave`] answer it with the state's
//! module `outside`, and show it as a drag of rows shows: the place under the pointer
//! (`ui_bridge::drop_spot`), the badge beside it, the frame of the place, the time of a rest.
//! Each borrows the state briefly, and answers that nothing is done when it is borrowed already
//! (the system may call it from a loop of its own that runs inside the app's code); a drop's
//! effects are carried out on the next turn of the event loop, once the system has its answer.
//! The system tells of it through the window's drop target (`rf_platform::dnd`), which goes on
//! the window's handle at each show of the window, again for a new handle (module `drops`,
//! [`window_shown`]). Where the platform has none (Linux), and where winit's own drop target
//! still takes the drag (macOS: over the title bar, or everywhere should the platform's view
//! over the content take no drag), winit tells only the files dropped on the window, one by one
//! (`DroppedFile`, without the pointer or the keys), which go into the folder the active pane
//! shows, as a copy (`Controller::file_dropped`).
//!
//! A drag of rows that goes past the window's edges goes on as the system's drag (DND-05 보내기,
//! `Controller::drag_leaves`), on the next turn of the event loop: Slint's drag ends with no
//! drop, what it started stops, and `rf_platform::dnd::drag_out` carries the items to the app
//! that takes them, with no borrow of the state held (on Windows the system's drag runs inside
//! that call, and the window's own drop target answers it there). The app deletes nothing once
//! it ends ([`AppState::drag_out_ended`]). Where the system takes no such drag (Linux), the drag
//! stays Slint's. While it is in flight, the app's other windows find what it carries in the
//! record the window leaves for them (`crate::windows::take_off`, DND-01 창↔창): one it comes over
//! takes it as a drag of rows from that window, by the rule between panes, and submits the job of
//! its drop itself, never calling into the window the rows came from
//! ([`AppState::drag_in_flight`]).
//!
//! The system's own menu of items (Windows' shell menu, OPS-05) and its picker of the ways to
//! share them (macOS) run on the UI thread, on the next turn of the event loop after they are
//! asked for, with no borrow of the state held (module `system_menu`).
//!
//! The job panel shows under the panes or in a window of its own (LAY-09, [`JobWindow`]), as
//! the layout says: both are a [`PanelHost`], given the same models and the same facts, and
//! their buttons and keys reach the controller the same way. The window of its own is made and
//! shown, or hidden, after a redraw, once no borrow of the state is held
//! ([`Controller::place_job_panel`]); its close button puts the panel back under the panes.
//! While jobs are under way a timer takes a sample of their speeds every second for the graphs
//! of their rows ([`Controller::sample_speeds`]).
//!
//! The notifications of jobs that ended go to the system on worker threads too
//! ([`OsNotifier`]), and a job's log is written on one ([`jobs::save_log`]). While the window is
//! hidden and the jobs go on behind the tray icon (XFER-15), the icon follows the state at each
//! redraw ([`Tray`]); the event loop runs until the controller ends it, so the hidden window
//! does not end it, and the app ends as it always does: settings, then the engine.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use jiff::tz::TimeZone;
use rf_core::{AppPaths, Os, VPath};
use rf_ipc::{OpenRequest, OpenTarget};
use rf_jobs::{JobEvent, TransferMode};
use rf_platform::KnownFolder;
use rf_platform::dnd::{
    self, DragMods, DropEffect, DropHint, DropRegistration, DroppedItems, Effects,
};
use rf_platform::shell::{Owner, WindowPoint};
use rf_platform::window::{Told, WindowError};
use rf_vfs::CancelToken;
use slint::language::DragAction;
use slint::winit_030::winit::event::{
    ElementState, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent as WinitEvent,
};
use slint::winit_030::winit::keyboard::ModifiersState;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{
    CloseRequestResponse, ComponentHandle, DataTransfer, ModelRc, SharedString, TimerMode, VecModel,
};

use crate::collections::{Collections, Loaded, collection_path};
use crate::config_file::Saver;
use crate::counting::desk::Desk;
use crate::dialogs::{Modal, NameDialog};
use crate::files::Files;
use crate::format::folder_label;
use crate::gathered::wearing_path;
use crate::hashing::{self, HASH_CHUNK, HashNews, PROGRESS_GAP};
use crate::history::Way;
use crate::icons::{IconShelf, IconSource};
use crate::instance::RequestStop;
use crate::jobs::{self, Jobs, QUIT_TIMEOUT, Started};
use crate::keys::{self, Command, Mods};
use crate::loader::{CopyChecks, LoadEvent, LoadTicket, Loader, Looked, Snapshot};
use crate::notify::{NOTICE_WAIT, Notifier, OsNotifier, SlintTray, Tray};
use crate::open::ShellNews;
use crate::pane::{Recheck, TabPlace};
use crate::pick::POLICIES;
use crate::places::{self, Place};
use crate::preview::{self, PREVIEW_DELAY};
use crate::properties::{MeasureNews, Tally};
use crate::resolver::Question;
use crate::search::{SearchField, SearchKind, SearchLabel};
use crate::settings::{
    FilterBy, FontScale, Look, OnError, PickStart, Session, Settings, Waiting, WindowSession,
};
use crate::state::long_press::Spot;
use crate::state::{
    AppState, ClipboardFailure, ClipboardWork, CollectionAsk, Column, DiskHere, DropSpot,
    EJECT_COMMAND, Effect, Ejects, Flight, Hover, JobSeed, LEFT, Layout, LinkFacts, MenuShown,
    OfferKey, Paging, PathForm, PickedIn, RIGHT, RecentAt, SavedPlace, Screen, ShellWork, SideRow,
    StickerAsk, Subfolders, TRASH_COMMANDS, TreeMode, USAGE_COMMAND, Unkept, asked_target,
    by_trash, dropped_effect, preview_width, start_folders, start_place,
};
use crate::stickers::past::Said;
use crate::stopping::Stopping;
use crate::ui_bridge::{
    self, PaneModels, PickModels, PreviewModels, PropertiesModels, RecentBlock, RecentFolder,
    RowSlot, SEARCH_NAMES, TreeRows, post,
};
use crate::windows::{self, WindowId};
use crate::{
    DialogKind, DragPointer, DropPlace, FolderMenuRow, HistoryRowView, ItemMenu, JobRowView,
    JobWindow, MainWindow, RecentRowView, StatusFit, TabDrop, VisitEntry, open, words,
};

mod ai;
mod app_menu;
mod archive;
mod asked;
mod batch;
mod beside;
pub mod clipboard;
mod collections;
mod compare;
mod composed;
mod convert;
mod disks;
mod document;
mod dresser;
mod drops;
mod dups;
mod eject;
mod formats;
mod held_keys;
mod icons;
mod light;
mod matcher;
pub mod menus;
mod newest;
pub(crate) mod own_theme;
mod pack;
mod pdf;
mod persist;
mod photo;
mod photo_reader;
mod playing;
mod pointer;
mod previewer;
mod properties;
mod removal;
mod requests;
mod resident;
mod sorter;
mod spring;
pub mod stickers;
mod sums;
mod system_menu;
mod tagging;
#[doc(hidden)]
pub mod testkit;
mod text;
mod thumber;
mod told;
mod transfers;
mod tray;
mod update;
mod usage;
mod viewer;
mod winx;

pub use app_menu::follow_app_menu;
pub use asked::{MOST_PLACES, hear_others};
use clipboard::{Clipper, Done, OsClipboard};
use collections::KeptCollections;
pub use collections::LastCollections;
use compare::ComparePlace;
use composed::Composed;
use disks::Disks;
pub use disks::hear_disks;
use dresser::Dresser;
use drops::{DropTarget, WindowDrops};
use dups::DupsPlace;
use formats::WrittenBy;
pub(crate) use formats::write_by;
use held_keys::HeldKeys;
use icons::Iconer;
use matcher::Matcher;
use newest::Outcome;
use pdf::PdfPlace;
pub use persist::{FINAL_SAVE_WAIT, RESTORE_WAIT, RESTORE_WORKERS, SAVE_DELAY};
use persist::{SaveLedger, WindowKept, logical, look_for, wait_for};
pub(crate) use persist::{
    density_number, density_of, language_number, language_of, theme_number, theme_of,
};
use photo::PhotoPlace;
pub use photo_reader::PhotoReader;
pub use previewer::Previewer;
use properties::{Hasher, Measurer};
pub use requests::serve_requests;
use sorter::Sorter;
use spring::Spring;
use stickers::KeptStickers;
pub use stickers::LastStickers;
use sums::Counter;
use text::TextPlace;
use thumber::Thumber;
use told::FactsReader;
pub use tray::{place_shown, show_at_start, watch_taskbar};
use usage::UsagePlace;

/// How long the worker waits after a folder's watch ended before it looks for the folder:
/// a folder replaced in one go (`rm -rf dist && mkdir dist`) is back by then, and is listed
/// again instead of being left for its parent.
pub const VANISHED_SETTLE: Duration = Duration::from_millis(300);

/// How often the clipboard's change count is asked while items the window cut are on it.
pub const CLIPBOARD_POLL: Duration = Duration::from_millis(500);

/// Calls `f` with the controller of the window `id`; `None`, without calling it, when that
/// window is not open (before it opens, after it closes, or on another thread).
pub fn with<R>(id: WindowId, f: impl FnOnce(&Controller) -> R) -> Option<R> {
    windows::with(id, f)
}

/// Hands an event of the job engine to the windows, from any thread (the bridge thread of
/// [`Jobs::start`]): every window shows the jobs, whichever started them. The news of the
/// journal goes to the window that was active last only, which tells it once.
pub fn job_event(event: JobEvent) {
    if let JobEvent::Finished { report, .. } = &event {
        sums::follow_job(report);
        // Before the windows list anew what the job has touched. They have the labels in common.
        let (report, heard) = (Arc::clone(report), SystemTime::now());
        windows::post_active(move |c| c.labels_follow(report, heard));
    }
    if matches!(
        event,
        JobEvent::Recovered { .. } | JobEvent::JournalError { .. }
    ) {
        windows::post_active(move |c| c.job_event(event));
    } else {
        windows::post_all(move |c| c.job_event(event.clone()));
    }
}

/// Hands a question of a job to the windows ([`ask_question`]), from the job's worker thread;
/// `false` when the event loop has ended, and nobody is left to answer it.
pub fn post_question(question: Question) -> bool {
    slint::invoke_from_event_loop(move || ask_question(question)).is_ok()
}

/// A question of a job, on the thread of the event loop: the window active last of those that
/// show their folders asks it at once ([`beside::ready_window`]), as a closing window's
/// questions go. While no window shows its folders yet, the one active last keeps it until its
/// state comes. Without a window (the last has closed) the question stays open until the
/// engine's end releases it.
fn ask_question(question: Question) {
    if let Some(id) = beside::ready_window().or_else(windows::active) {
        with(id, |c| c.question(question));
    }
}

/// A second start of the app asked this one to show its window ([`crate::instance`]), from
/// the thread that looks for such requests: the window that was active last shows.
pub fn show_requested() {
    windows::post_active(Controller::show_asked);
}

/// The clean removal (`--cleanup`) asked this one to end ([`crate::instance`]),
/// from the thread that looks for such requests: the app ends with every window as by 끝내기,
/// with the question about running jobs in the window active last, for which it comes back
/// from behind the tray icon ([`Controller::quit_app`]).
pub fn quit_requested() {
    windows::post_active(Controller::quit_app);
}

/// The event loop starts (winit's `resumed`), before it makes the windows shown before it:
/// every window the start opened goes where the settings say it was, on the screens
/// `event_loop` tells of, the system's main one first ([`crate::state::placement`], LAY-07);
/// one off every screen where the system puts a new window. Once for each; nothing before the
/// controllers are there.
pub fn place_window(event_loop: &slint::winit_030::winit::event_loop::ActiveEventLoop) {
    // The windows a start at sign-in left hidden are placed as they show ([`place_shown`]).
    if resident::start_hidden() {
        return;
    }
    let screens = persist::screens(
        event_loop.primary_monitor().as_ref(),
        event_loop.available_monitors(),
    );
    windows::for_each(|c| c.place_window(&screens));
}

/// The window `id` shows (its first show, its return from the tray): once its winit window is
/// there, which it is not until the event loop runs at the first show and which may be a new
/// one after the tray, the window's drop target takes the system's drags on it (DND-05 받기),
/// and at the first show a window the start asked to be maximized is maximized once more
/// ([`Controller::maximize_as_placed`]), and the window that was active last takes the keyboard
/// from the others the start opened ([`Controller::focus_as_started`]). Nothing for a window of another backend than winit's
/// (the tests').
pub fn window_shown(window: &MainWindow, id: WindowId) {
    rf_platform::desktop::show_in_dock(true);
    let weak = window.as_weak();
    let _ = slint::spawn_local(async move {
        let Some(window) = weak.upgrade() else {
            return;
        };
        // The winit window is let go at once: a window held this way would stay on screen
        // after a hide.
        let made = window.window().winit_window().await.is_ok();
        if made {
            with(id, |c| {
                c.follow_window();
                c.light_shown();
                c.sums_wake();
                c.maximize_as_placed();
                c.focus_as_started();
            });
        }
    });
}

/// Hands the windows `stop`, which the app's end uses as it begins, so that no second start's
/// request to show a window is taken by an app that is ending (`Controller::quit`).
pub fn stop_requests_at_quit(stop: RequestStop) {
    windows::with_active(|c| *c.request_stop.borrow_mut() = Some(stop));
}

/// Opens `file` with the system's default app, on a worker thread; a failure shows as a notice
/// in the window `id`.
fn open_file(id: WindowId, file: VPath) {
    open::open_file(file, move |kind| {
        post(id, move |c| c.notice(&words::cannot_open(kind)));
    });
}

/// Asks the system for `work` on a worker thread ([`open::shell`]), with the app's window
/// `owner` for its dialogs; what it has for the window `id` comes back to
/// [`Controller::shell_news`].
fn ask_system(id: WindowId, work: ShellWork, owner: Owner) {
    open::shell(work, owner, move |news| {
        post(id, move |c| c.shell_news(news));
    });
}

/// What the window starts with, besides the job engine.
#[derive(Debug)]
pub struct Startup {
    /// What the command line asks the app to open (WINX-05, [`crate::StartRequest`]): the left
    /// pane of the window that was active last shows the folder, in a new tab after the tabs of
    /// the last run (or the one of them that shows it), and has the keyboard; a file's folder
    /// opens with the file selected, and so are the items the request names there. Home, 내 PC
    /// and 휴지통 open the same way; the active pane's last folder is the one it shows. The
    /// Win+E key's request (`--wine`) opens the place `win_e_opens` says.
    pub start: Option<OpenRequest>,
    /// The start at sign-in (`--resident`): the windows wait behind the tray icon while the
    /// settings say that the app is resident, and show as ever while they do not.
    pub hidden: bool,
    /// The settings of the last run ([`crate::settings::load`]).
    pub settings: Settings,
    /// Writes them back (or, when the file there could not be read, writes nothing).
    pub saver: Saver,
    /// The collections of the last run ([`crate::collections::load`]).
    pub collections: Loaded,
    /// How the app reaches files, its jobs among it.
    pub files: Files,
    /// The app's folder for logs, where a job's log goes unless the user chooses another.
    pub log_dir: Option<VPath>,
    /// The app's cache folder, which the thumbnails' disk cache is under.
    pub cache_dir: PathBuf,
    /// Where the settings file that could not be used was moved to ([`crate::settings::Loaded::backup`]): the
    /// window says so once it is open.
    pub settings_backup: Option<PathBuf>,
    /// The theme of the user's own file is chosen, and the file cannot be used
    /// ([`own_theme::at_start`]): the window tells of it once it is open.
    pub own_theme_left: bool,
    /// The app id the notifications go out under on Windows
    /// ([`rf_platform::desktop::notification_app_id`]).
    pub notification_app_id: Option<&'static str>,
    /// The folders of the app, which 완전 삭제… deletes the contents of.
    pub paths: AppPaths,
    /// The executable that runs, when the system says where it is: the app bundle on macOS and
    /// the uninstaller on Windows are found from it.
    pub exe: Option<PathBuf>,
    /// What the bottom of 보기 ▸ 설정 offers for removing the app
    /// ([`removal::detect`](crate::removal::detect)).
    pub removal_offer: Option<crate::removal::Offer>,
    /// What 보기 ▸ 설정 ▸ 탐색기 대체 (실험적) can offer ([`crate::winx::detect`]); `None` where
    /// the system does not offer it.
    pub winx: Option<crate::winx::Offer>,
    /// What 보기 ▸ 설정 ▸ 로그인할 때 시작하고 트레이에 남기 can offer
    /// ([`crate::resident::detect`]); `None` where the system does not offer it.
    pub resident: Option<crate::resident::Offer>,
    /// What 보기 ▸ 설정 ▸ 다른 앱의 'Finder에서 보기'를 여기서 열기 can offer
    /// ([`crate::viewer::detect`]); `None` where the system has no file viewer to choose.
    pub viewer: Option<crate::viewer::Offer>,
    /// How this copy replaces itself with a newer version ([`crate::update::detect`]).
    pub update: crate::update::UpdateWay,
}

/// Opens the windows of the last run (LAY-07, [`open_windows`]): `window` is the one that was
/// active last, the active one of the list from now on. Starts finding the folders of each
/// one's tabs ([`hear_disks`] finds the sidebar's places, for them all), and returns the id of `window`,
/// which shows the folder the app is asked to open (`Startup::start`) and the notice of a
/// settings file backed up. The list of windows holds the controllers, each with the job engine
/// `jobs`: each is reachable through [`with`] until its window closes, or until [`end`], and
/// nothing else keeps it. The start's others show before `window` ([`show_other_windows`]).
pub fn begin(window: &MainWindow, startup: Startup, jobs: Jobs) -> WindowId {
    let Startup {
        mut start,
        hidden,
        mut settings,
        saver,
        collections,
        files,
        log_dir,
        cache_dir,
        settings_backup,
        own_theme_left,
        notification_app_id,
        paths,
        exe,
        removal_offer,
        winx: winx_offer,
        resident: resident_offer,
        viewer: viewer_offer,
        update: update_way,
    } = startup;
    let (collections, collections_backup) = KeptCollections::of(collections, &saver);
    let ai = crate::ai::desk(paths.mode());
    crate::ai::start(&ai, &mut settings.ai);
    let mut shared = Shared::new(jobs, files, settings.clone(), saver);
    shared.ai = Arc::new(ai);
    shared.collections = Rc::new(collections);
    shared.stickers = Rc::new(KeptStickers::new(paths.data_dir().to_owned()));
    winx::set_run(
        winx_offer,
        Rc::clone(&shared.settings),
        shared.saver.clone(),
    );
    resident::set_run(
        resident_offer,
        Rc::clone(&shared.settings),
        shared.saver.clone(),
    );
    resident::follow_restart(&settings);
    viewer::set_run(
        viewer_offer,
        Rc::clone(&shared.settings),
        shared.saver.clone(),
    );
    shared.disks = Disks::begin();
    shared.notifier = OsNotifier::system(notification_app_id);
    // The check for a newer version, a little after the start, and the downloads of earlier
    // runs that are a day old go (PRD 4.3).
    update::start(&paths, update_way);
    *shared.removal.borrow_mut() = Some(removal::Context {
        paths,
        exe,
        offer: removal_offer,
    });
    shared.cache_dir = Some(cache_dir);
    shared.icon_source = Some(crate::icons::system_source());
    shared.log_dir = log_dir;
    // The Win+E key's request opens what the setting says, as it does in an app that runs.
    if let Some(start) = start.as_mut() {
        start.target = asked_target(start, settings.win_e_opens);
    }
    let (id, opened) = open_windows(window, &settings, &shared, removal_offer);
    if hidden && rf_platform::desktop::TRAY && resident::is_on(&settings) {
        with(id, Controller::wait_in_tray);
    }
    let mut ids = Vec::with_capacity(opened.len());
    for (opened, loader, session) in opened {
        let start = if opened == id { start.take() } else { None };
        find_folders(opened, loader, session, start);
        ids.push(opened);
    }
    if let Some(backup) = settings_backup {
        // Runs once the event loop does, that is, once the window is open.
        post(id, move |c| c.notice(&words::settings_backed_up(&backup)));
    }
    if own_theme_left {
        post(id, |c| c.notice(words::theme_file_left()));
    }
    if let Some(backup) = collections_backup {
        let text = words::collections_backed_up(&backup);
        post(id, move |c| c.notice(&text));
    }
    // The File Explorer replacement the settings ask for is made again where it is not the one
    // in place, or put back where they do not ask for it (WINX-01), on a worker, from whatever
    // window is active then.
    windows::post_active(Controller::check_winx_at_start);
    // So is the start at sign-in (WINX-04).
    windows::post_active(Controller::check_resident_at_start);
    // The setting of the file viewer follows what is in place (MACX-01).
    windows::post_active(Controller::check_viewer_at_start);
    // The labels and tags come after the window shows, however many there are.
    windows::post_active(Controller::read_stickers);
    find_media(ids);
    id
}

/// Makes the windows of `settings` ([`Settings::window_list`]) in the order they opened at the
/// last end, each with its own part of the settings and a controller that shares `shared`:
/// `window` is the one that was active last, and the start's others are made here (one that
/// cannot be made is left out). Each one gets the theme and its size and layout (before it
/// shows), joins the list of windows and has its callbacks connected; the one active last is
/// the active one of the list. Gives its id, and each window's id, loader and the tabs its panes
/// are to show once their folders have been looked at.
fn open_windows(
    window: &MainWindow,
    settings: &Settings,
    shared: &Shared,
    removal_offer: Option<crate::removal::Offer>,
) -> (WindowId, Vec<(WindowId, Loader, Session)>) {
    let (parts, active) = settings.window_list();
    let several = parts.len() > 1;
    let mut opened = Vec::with_capacity(parts.len());
    let mut active_id = None;
    for (at, part) in parts.iter().enumerate() {
        let made;
        let shown = if at == active {
            window
        } else {
            let Ok(other) = ui_bridge::new_main_window() else {
                continue;
            };
            other.set_app_title(rf_core::identity::DISPLAY_NAME.into());
            made = other;
            &made
        };
        dress_window(shown, settings, part, removal_offer);
        let id = windows::reserve();
        let controller = Rc::new(Controller::with_shared(shown, id, part, shared.clone()));
        if at == active {
            active_id = Some(id);
            // In front of the others, which show before it, with the keyboard.
            controller.focus_after_show.set(several);
        }
        opened.push((id, controller.loader.clone(), part.session()));
        windows::insert(id, Some(shown), controller);
        connect(shown, id);
        // Again, now that the controller hears of it: the light takes its colors from it.
        shown.invoke_show_theme();
        watch_winit_events(shown, id);
    }
    let id = active_id.expect("the window active last is always opened");
    windows::activate(id);
    if several {
        // What comes to the front by itself as the others find their folders leaves it there.
        windows::set_start_front(id);
    }
    (id, opened)
}

/// Shows the windows [`begin`] opened besides the one that was active last, `active`, in the
/// order they opened: before it, which shows last, in front. A window that cannot show is none:
/// it leaves the list.
fn show_other_windows(active: WindowId) {
    for id in windows::in_order() {
        if id == active {
            continue;
        }
        let Some(window) = with(id, |c| c.window.upgrade()).flatten() else {
            continue;
        };
        if window.show().is_ok() {
            window_shown(&window, id);
        } else {
            windows::close(id);
        }
    }
}

/// Gives `window` what it shows before its first frame, from `settings` and from its own part of
/// them, `part`: its size, its theme, density, size of text and language, its layout, the keys
/// of its menus, and what the system and `removal_offer` let it offer.
fn dress_window(
    window: &MainWindow,
    settings: &Settings,
    part: &WindowSession,
    removal_offer: Option<crate::removal::Offer>,
) {
    if let Some((width, height)) = part.window_size() {
        window.set_start_width(logical(width));
        window.set_start_height(logical(height));
    }
    // The tokens of the theme before the first frame; the window asks again whenever its
    // theme changes.
    ui_bridge::follow_theme(window);
    window.set_theme_choice(theme_number(settings.theme));
    window.set_light_motion(persist::motion_number(settings.light_motion));
    window.set_density(density_number(settings.density));
    window.set_font_scale(i32::from(settings.font_scale.percent()));
    window.set_language_choice(language_number(settings.language));
    window.invoke_show_theme();
    // The layout of the last run from the start, before the panes' folders are known.
    show_layout(window, part.layout.layout(), false);
    ui_bridge::show_shortcuts(window, Os::CURRENT);
    window.set_system_menu_offered(rf_platform::shell::SYSTEM_MENU);
    window.set_removal_offer(crate::removal::Offer::number(removal_offer));
    window.set_remove_app_title(words::remove_app_menu().into());
    window
        .global::<ItemMenu<'_>>()
        .set_shares(rf_platform::shell::SHARES);
}

/// Finds the folders the window `id` opens at, on a worker thread with `loader`: those of the
/// tabs of `session`, and the place `start` names, the command line's ([`Startup::start`]), in
/// a new tab after them; the window's panes show them once they are known
/// ([`Controller::open`]), with the items `start` names selected.
fn find_folders(id: WindowId, loader: Loader, session: Session, start: Option<OpenRequest>) {
    spawn_worker(id, "rf-ui-start", move || {
        // The first read of the rights of a symbolic link is made here, not by the first menu.
        let _ = rf_platform::symlink_needs_privilege_cached();
        let home = rf_platform::known_folder(KnownFolder::Home);
        let documents = rf_platform::known_folder(KnownFolder::Documents);
        let root = std::path::absolute(std::path::MAIN_SEPARATOR_STR)
            .ok()
            .and_then(|path| VPath::local(path).ok());
        let current_dir = std::env::current_dir().ok();
        let tz = TimeZone::try_system().unwrap_or(TimeZone::UTC);
        let (target, mut select) = start.map_or((None, Vec::new()), |start| {
            (Some(start.target), start.select)
        });
        let path = match &target {
            Some(OpenTarget::Path(path)) => Some(path.as_path()),
            _ => None,
        };
        let folders = start_folders(
            path,
            current_dir.as_deref(),
            home.as_ref(),
            documents.as_ref(),
            root.as_ref(),
        );
        let (Some((mut left, right)), Some(fallback)) = (folders, home.clone().or(root)) else {
            return;
        };
        // `left` is the path asked for, made whole, if one was: it is looked at once, with the
        // tabs' folders and within the same wait, so a slow or sleeping drive keeps the window
        // waiting no longer than for them; whether it is a file is told there too.
        let asked = matches!(target, Some(OpenTarget::Path(_))).then(|| left.clone());
        let mut folders = session.folders();
        if let Some(asked) = asked.as_ref().filter(|asked| !folders.contains(asked)) {
            folders.push(asked.clone());
        }
        let count = folders.len();
        let checks = look_for(folders, RESTORE_WORKERS, move |path| {
            if asked.as_ref() == Some(path) {
                loader.look_at_asked(path)
            } else {
                Looked::from(loader.look_at(path))
            }
        });
        let found = wait_for(&checks, count, RESTORE_WAIT);
        let (mut session, mut waiting) = session.resolve(&fallback, |path| {
            found.get(path).map(|looked| looked.found())
        });
        let mut left_out = None;
        // Not known in time: a folder, which lists or tells why not.
        let looked = found.get(&left).copied();
        let started = target.as_ref().and_then(|target| {
            start_place(target, &left, home.as_ref(), |_| {
                looked.unwrap_or(Looked::Folder)
            })
        });
        if let Some(started) = started {
            // A gone folder adds no tab (`Session::with_start`).
            let shown;
            let found = started.found(looked);
            (session, shown) = session.with_start(started.folder.clone(), found, &mut waiting);
            left_out = (!shown).then(|| started.folder.clone());
            left = started.folder;
            select.extend(started.item);
        }
        post(id, move |c| {
            if !select.is_empty() {
                c.early.borrow_mut().push(Early::Select(select));
            }
            c.open(left, right, session, &waiting, home, &tz);
        });
        if let Some(folder) = left_out {
            post(id, move |c| c.notice(&words::start_folder_gone(&folder)));
        }
        // The folders not known in time, as they come.
        for (path, what) in checks {
            post(id, move |c| {
                c.update(|state| state.restored_folder(&path, what.found()));
            });
        }
    });
}

/// Finds for the window `id`, which 새 창 opened before they were known, the places of the sidebar and the
/// program that converts sounds and videos.
fn find_places(id: WindowId) {
    with(id, |c| c.disks.find());
    find_media(vec![id]);
}

/// Looks on a worker for the program that converts sounds and videos, for the windows `ids`.
fn find_media(ids: Vec<WindowId>) {
    if let Some(&first) = ids.first() {
        spawn_worker(first, "rf-ui-media", move || convert::tell_media(&ids));
    }
}

/// The app's end when the event loop ends under the app, called from the loop's `exiting`
/// ([`crate::run`]). On macOS, ⌘Q, the app menu's 종료 and the Dock's 종료 make the system end
/// the process right after that (`terminate:`), so nothing after the loop runs: with no job running,
/// for which the app asks first ([`app_menu::may_end`]), and as the user signs out. Waits for the end of the window's close button
/// when it is under way; else does that end without its question (the settings written, the
/// engine shut down, the questions released) and waits for it. The jobs under way are stopped
/// as at any other end, and the next start offers them again. Nothing when there is no
/// controller or the end is done. Blocks the thread of the event loop (on macOS the main
/// thread, while the system waits to end the process) for [`END_WAIT`] at most, about 32.5 s.
pub fn end_at_exit() {
    if let Some(Some(pending)) = windows::with_active(Controller::end_for_exit) {
        let _ = pending.join();
    }
}

/// The text of the settings to write as the app ends, with every open window's own part, from
/// the window active last of those that show their folders ([`Controller::final_settings`]);
/// `None` when no window shows its folders, when an end took it before, or when the settings
/// may not be written.
pub fn final_settings() -> Option<String> {
    let id = beside::ready_window().or_else(windows::active)?;
    with(id, Controller::final_settings).flatten()
}

/// The collections to write as the app ends, when this run changed them.
pub fn final_collections() -> Option<LastCollections> {
    with(windows::active()?, |c| c.collections.last()).flatten()
}

/// The labels and tags to write as the app ends, when this run changed them.
pub fn final_stickers() -> Option<LastStickers> {
    with(windows::active()?, |c| c.stickers.end()).flatten()
}

/// How long the app's end waits for the clipboard to be emptied of a cut cancelled with Esc
/// that it may still hold ([`AppState::cut_left_on_clipboard`]).
pub const CLEAR_AT_END: Duration = Duration::from_millis(500);

/// How long the work of the app's end takes at most: the clipboard
/// ([`CLEAR_AT_END`], 0.5 s), the settings ([`FINAL_SAVE_WAIT`], 2 s), the update's check or
/// download that stops ([`update::STOP_WAIT`], 1 s), the jobs ([`QUIT_TIMEOUT`], 5 s) and the
/// journal's last records after them ([`rf_jobs::JOURNAL_GRACE`], 2 s), and the last
/// notifications ([`NOTICE_WAIT`], 2 s), and the pages on their way to a printer ([`PRINT_WAIT`],
/// 20 s).
pub const END_WAIT: Duration = CLEAR_AT_END
    .saturating_add(FINAL_SAVE_WAIT)
    .saturating_add(update::STOP_WAIT)
    .saturating_add(QUIT_TIMEOUT)
    .saturating_add(rf_jobs::JOURNAL_GRACE)
    .saturating_add(NOTICE_WAIT)
    .saturating_add(PRINT_WAIT);

/// How long the app's end waits for the pages of a document that are on their way to a printer:
/// what is not there by then is not printed.
const PRINT_WAIT: Duration = Duration::from_secs(20);

/// What the app's end does on a worker, after the windows' part ([`End`]): the cancelled cuts
/// the clipboard may still hold are emptied (waiting [`CLEAR_AT_END`] at most for them all; one
/// that stays is noted in the log), `last`, the text of the settings, the collections, and the labels
/// and tags are written (waiting [`FINAL_SAVE_WAIT`] at most for them all), the update's check or
/// download and what is asked of a service of AI, told to stop, end (waiting
/// [`update::STOP_WAIT`] at most for them all: curl does not outlive the app, nor what it wrote), then the
/// engine shuts down and the jobs' questions are released ([`Jobs::close_down`]), the copies made
/// of files in archives to open them are deleted ([`Files::delete_copies`]), and the last
/// notification, of the jobs that ended behind the tray icon, is waited for ([`NOTICE_WAIT`] at
/// most), and so are the pages on their way to a printer ([`PRINT_WAIT`] at most). Blocks: a
/// worker's.
fn end_work(end: End) {
    let End {
        jobs,
        saver,
        notifier,
        last,
        collections,
        stickers,
        cleared,
        network,
        files,
    } = end;
    // One wait for all the windows' cuts: the clipboard is one.
    let until = Instant::now() + CLEAR_AT_END;
    for cleared in cleared {
        match cleared.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Ok(_)) => {}
            Ok(Err(failure)) => log_cut_left(&format!("{failure:?}")),
            Err(_) => log_cut_left("the clipboard did not answer in time"),
        }
    }
    // First: they do not wait for the engine, and an end forced while it shuts down does not
    // lose them.
    let until = Instant::now() + FINAL_SAVE_WAIT;
    if let Some(text) = last {
        let _ = saver.save_within(text, FINAL_SAVE_WAIT);
    }
    if let Some(collections) = collections {
        collections.save_within(until.saturating_duration_since(Instant::now()));
    }
    if let Some(stickers) = stickers {
        stickers.save_within(until.saturating_duration_since(Instant::now()));
    }
    network.wait(update::STOP_WAIT);
    jobs.close_down(QUIT_TIMEOUT);
    // After the jobs, which may be making one.
    files.delete_copies();
    // The last notification is not cut off by the end of the app.
    notifier.wait_idle(NOTICE_WAIT);
    crate::pdf::print::finish(PRINT_WAIT);
}

/// The end at the loop's exit apart from the controller ([`Controller::end_for_exit`]): the
/// worker of the end under way, `pending`, to wait for; else, unless the end is done
/// (`closed`), the work of an end, made by `work` only then, on a worker that `spawn` starts.
/// A worker that cannot start leaves the work to this thread, which does it before it returns
/// `None`. Either way the work runs once.
fn end_once<W: FnOnce() + Send + 'static>(
    pending: Option<JoinHandle<()>>,
    closed: bool,
    work: impl FnOnce() -> W,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
) -> Option<JoinHandle<()>> {
    if pending.is_some() {
        return pending;
    }
    if closed {
        return None;
    }
    // Shared, so that the work is still here when the worker could not take it.
    let work = Arc::new(Mutex::new(Some(work())));
    let taken = Arc::clone(&work);
    let started = spawn(Box::new(move || {
        if let Some(work) = taken.lock().unwrap_or_else(PoisonError::into_inner).take() {
            work();
        }
    }));
    if let Ok(worker) = started {
        return Some(worker);
    }
    // No worker: the end is done here, the loop being over anyway.
    if let Some(work) = work.lock().unwrap_or_else(PoisonError::into_inner).take() {
        work();
    }
    None
}

/// What the work of the app's end takes along to its worker ([`end_work`]).
struct End {
    jobs: Jobs,
    saver: Saver,
    notifier: OsNotifier,
    /// The last text of the settings, unless an end took it before.
    last: Option<String>,
    /// The collections, when this run changed them.
    collections: Option<LastCollections>,
    /// The labels and tags, when this run changed them.
    stickers: Option<LastStickers>,
    /// The answers of the clipboard's workers to the emptying of the cancelled cuts, one for
    /// each window that had one due.
    cleared: Vec<Receiver<Result<bool, ClipboardFailure>>>,
    /// What uses the network, told to stop: the update's check or download ([`update::stop`]), and
    /// what is asked of a service of AI ([`crate::ai::desk::Desk::stop_all`]).
    network: Stopping,
    files: Files,
}

/// Notes that a cut cancelled with Esc may still be on the clipboard as the app ends, and why:
/// a paste in another app could still move the items. The window is going, so nothing else can
/// tell the user.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log_cut_left(why: &str) {
    eprintln!("a cut cancelled with Esc may still be on the clipboard: {why}");
}

/// Drops the windows' controllers of this thread, which stops every listing and watch, and
/// stops an update's check or download under way and what is asked of a service of AI, waiting
/// [`update::STOP_WAIT`] at most for them (nothing is left to stop after the normal end, which did
/// it already).
pub fn end() {
    let ai = windows::with_active(|c| c.ai.stop_all());
    windows::clear();
    let network = update::stop().and(ai.unwrap_or_default());
    let _ = network.wait(update::STOP_WAIT);
}

/// Runs `f` on a new thread. A thread that cannot start (the system is out of threads or
/// memory) leaves its work undone, and a notice in the window `id` says so.
fn spawn_worker(id: WindowId, name: &str, f: impl FnOnce() + Send + 'static) {
    if std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(f)
        .is_err()
    {
        post(id, |c| c.notice(words::background_failed()));
    }
}

/// Whether Shift counts as held for a choice made in a menu on `os`: where the system tells the
/// keys held now (`live`, Windows and macOS), that answer alone, since a menu of the system's own
/// ran a loop in which the window may have missed the release of a Shift it heard pressed (a stale
/// `heard` would open the picker for a plain click); elsewhere, where winit tells every change
/// and `live` says nothing, what the window `heard`.
fn menu_choice_shift(os: Os, live: bool, heard: bool) -> bool {
    match os {
        Os::Windows | Os::MacOs => live,
        Os::Other => heard,
    }
}

/// Whether the news of a job needs 되돌리기 기록 drawn again. A progress tick changes neither
/// the history nor the listings its rows are judged by, and judging them is the work of a
/// listing's size on the UI thread, at the rate of the ticks; a change of a job's state can
/// change whether an undo may start, and so the button of the first row.
fn redraws_history(event: &JobEvent) -> bool {
    !matches!(event, JobEvent::Progress { .. })
}

/// Gives the window the payloads of the drags it starts with: a drag only begins on a press whose
/// area has one, and the press readies the drag's own. The same for a drag of a tab (id 0 is no
/// tab's), and for a favorite's row, whose press readies its own after the drag area has looked:
/// this one belongs to no favorite.
fn set_first_drag_payloads(window: &MainWindow) {
    window.set_drag_data(ui_bridge::drag_payload(0));
    window.set_tab_drag_data(ui_bridge::tab_payload(0));
    window.set_favorite_drag_data(ui_bridge::favorite_payload(usize::MAX, ""));
}

/// The pane a callback's `side` names: 1 is the right one, anything else the left one.
fn side(side: i32) -> usize {
    if side == 1 { RIGHT } else { LEFT }
}

/// A row or tab position from Slint; `None` for a negative one.
fn index(index: i32) -> Option<usize> {
    usize::try_from(index).ok()
}

/// `value` as a number for the window, at most `i32::MAX`.
fn number(value: usize) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// The 보기 menu's theme, density and size of text (THEME-07), to the controller.
fn connect_look(window: &MainWindow, id: WindowId) {
    light::connect_light(window, id);
    window.on_motion_chosen(move |choice| {
        if let Some(motion) = persist::motion_of(choice) {
            with(id, |c| c.choose_motion(motion));
        }
    });
    window.on_theme_chosen(move |choice| {
        if let Some(theme) = theme_of(choice) {
            with(id, |c| c.choose_theme(theme));
        }
    });
    window.on_density_chosen(move |density| {
        if let Some(density) = density_of(density) {
            with(id, |c| c.choose_density(density));
        }
    });
    window.on_font_scale_chosen(move |percent| {
        if let Some(scale) = FontScale::of_percent(i64::from(percent)) {
            with(id, |c| c.choose_font_scale(scale));
        }
    });
    window.on_language_chosen(move |choice| {
        if let Some(language) = language_of(choice) {
            with(id, |c| c.choose_language(language));
        }
    });
}

/// The callbacks of the keys pressed in the panes, and of those the filter box hands on.
fn connect_keys(window: &MainWindow, id: WindowId) {
    window.on_key(move |text, ctrl, shift, alt, meta, repeat| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        with(id, |c| c.key(&text, mods, repeat)).unwrap_or(false)
    });
    window.on_filter_key(move |text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        keys::filter_command(&text, mods, Os::CURRENT).is_some()
            && with(id, |c| c.key(&text, mods, false)).unwrap_or(false)
    });
}

/// What a pane offers in place of a folder that could not be read.
fn connect_refusal(window: &MainWindow, id: WindowId) {
    window.on_retry(move |s| {
        with(id, |c| c.update(|state| state.retry(side(s))));
    });
    window.on_privacy_settings(move |s| {
        with(id, |c| {
            c.update(|state| state.open_privacy_settings(side(s)));
        });
    });
}

fn connect(window: &MainWindow, id: WindowId) {
    connect_keys(window, id);
    window.on_command(move |name| {
        // The release of a long press on 뒤로 or 앞으로 that opened the visit history's menu
        // clicks nothing.
        if with(id, Controller::release_swallowed).unwrap_or(false) {
            return;
        }
        with(id, |c| c.command(&name));
    });
    window.on_tree_key(move |tree, text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        with(id, |c| c.tree_key(tree_index(tree), &text, mods)).unwrap_or(false)
    });
    window.connect_panel(id);
    connect_quick_look(window, id);
    playing::connect_player(window, id);
    document::connect_document(window, id);
    window.on_split_changed(move |share| {
        with(id, |c| {
            c.update(|state| {
                state.set_split_share(f64::from(share));
                Vec::new()
            });
        });
    });
    connect_look(window, id);
    window.on_window_resized(move || {
        with(id, Controller::window_resized);
    });
    window.on_pane_activated(move |s| {
        with(id, |c| {
            c.update(|state| {
                state.activate(side(s));
                Vec::new()
            });
        });
    });
    window.on_crumb_clicked(move |s, i| {
        with(id, |c| {
            c.update_at(i, |state, i| state.open_crumb(side(s), i));
        });
    });
    window.on_path_entered(move |s, text| {
        with(id, |c| c.update(|state| state.enter_path(side(s), &text)));
    });
    connect_address(window, id);
    connect_filter(window, id);
    connect_view(window, id);
    window.on_row_clicked(move |s, i, ctrl, shift, on_name| {
        with(id, |c| {
            // Before the press changes the selection: whether it may be a slow second click.
            if let Some(row) = index(i) {
                c.slow_press(side(s), row, ctrl || shift, on_name, Instant::now());
            }
            c.update_at(i, |state, i| state.press_row(side(s), i, ctrl, shift));
        });
    });
    window.on_visible_range(move |s, first, last| {
        with(id, |c| c.visible_range(side(s), first, last));
    });
    window.on_row_released(move |s, i| {
        // The release of a long press that opened a menu clicks nothing.
        if with(id, Controller::release_swallowed).unwrap_or(false) {
            return;
        }
        with(id, |c| {
            c.update_at(i, |state, i| state.release_row(side(s), i));
            c.slow_release(Instant::now());
        });
    });
    connect_checkboxes(window, id);
    window.on_row_activated(move |s, i| {
        with(id, |c| {
            // A double click opens: its first click renames nothing (OPS-02).
            c.slow_cancel();
            c.update_at(i, |state, i| state.open_pressed(side(s), i));
        });
    });
    connect_refusal(window, id);
    connect_sidebar(window, id);
    connect_visits(window, id);
    connect_drops(window, id);
    connect_tabs(window, id);
    connect_jobs(window, id);
    connect_pattern(window, id);
    pack::connect(window, id);
    ai::connect(window, id);
    convert::connect(window, id);
    tagging::connect(window, id);
    connect_search(window, id);
    batch::connect(window, id);
    connect_report(window, id);
    connect_pick(window, id);
    connect_properties(window, id);
}

/// The callbacks of the filter box and the chips beside it.
fn connect_filter(window: &MainWindow, id: WindowId) {
    window.on_filter_edited(move |text| {
        with(id, |c| c.update(|state| state.filter_edited(&text)));
    });
    window.on_filter_cleared(move || {
        with(id, |c| c.update(AppState::filter_cleared));
    });
    window.on_filter_chip_dropped(move |i| {
        with(id, |c| c.update_at(i, AppState::drop_worn_chip));
    });
}

/// The callbacks of the checkboxes (NAV-15) and of the long press's time (PICK-02).
fn connect_checkboxes(window: &MainWindow, id: WindowId) {
    // The checkbox of a row (NAV-15): selects or lets go of that row alone, and the head's of all.
    window.on_row_checkbox(move |s, i| {
        // The release of a long press that opened a menu ticks nothing.
        if with(id, Controller::release_swallowed).unwrap_or(false) {
            return;
        }
        with(id, |c| {
            c.update_at(i, |state, i| state.click_checkbox(side(s), i));
        });
    });
    window.on_all_checkbox(move |s| {
        with(id, |c| c.update(|state| state.toggle_all(side(s))));
    });
    window.on_long_press_ms_chosen(move |ms| {
        if let Ok(ms) = u16::try_from(ms) {
            with(id, |c| {
                c.update(|state| {
                    state.set_long_press_ms(ms);
                    Vec::new()
                });
            });
        }
    });
    window.on_open_in_chosen(move |choice| {
        if let Some(open_in) = ui_bridge::open_in_of(choice) {
            with(id, |c| {
                c.update(|state| {
                    state.set_open_in(open_in);
                    Vec::new()
                });
            });
        }
    });
}

/// The callbacks of the sidebar: a click on a row or its chevron, and the favorites (the press
/// that readies a drag of one, the items of the menus).
fn connect_sidebar(window: &MainWindow, id: WindowId) {
    window.on_tree_clicked(move |tree, i| {
        with(id, |c| c.tree_clicked(tree_index(tree), i));
    });
    window.on_tree_toggled(move |tree, i| {
        with(id, |c| c.tree_toggled(tree_index(tree), i));
    });
    window.on_favorite_pressed(move |i| {
        with(id, |c| c.favorite_pressed(i));
    });
    // The row's number is as it was when the menu opened: the controller knows the row itself.
    window.on_favorite_command(move |tree, _, name| {
        with(id, |c| c.side_row_chosen(tree_index(tree), &name));
    });
    window.on_row_command(move |tree, _, name| {
        with(id, |c| c.side_row_chosen(tree_index(tree), &name));
    });
    window.on_eject_pressed(move |tree, i| {
        with(id, |c| c.eject_pressed(tree_index(tree), i));
    });
    window.on_favorites_blank_command(move |tree, name| {
        with(id, |c| {
            c.update(|state| {
                state.activate_tree_pane(tree_index(tree));
                state.favorites_blank_command(&name)
            });
        });
    });
}

/// The callbacks of the visit history's menu under 뒤로 and 앞으로 (NAV-04): it is about to
/// show, and a line of it was chosen.
fn connect_visits(window: &MainWindow, id: WindowId) {
    window.on_visits_asked(move |way| {
        with(id, |c| c.show_visits(ui_bridge::way_of(way)));
    });
    window.on_visit_chosen(move |way, i| {
        with(id, |c| c.visit_chosen(way, i));
    });
}

/// What the menu of 놓을 때 묻기 chose (`drop-menu-chosen`): `move`, `copy`, `link`, `pack`, or `cancel`
/// (and anything else), which makes no drop.
fn drop_menu_chosen(name: &str, id: WindowId) {
    if name == "link" {
        with(id, |c| c.update(AppState::drop_menu_link));
        return;
    }
    if name == "pack" {
        with(id, |c| c.update(AppState::drop_menu_pack));
        return;
    }
    let mode = match name {
        "move" => Some(TransferMode::Move),
        "copy" => Some(TransferMode::Copy),
        _ => None,
    };
    with(id, |c| c.update(|state| state.drop_menu_chosen(mode)));
}

/// The callbacks of a drag of rows: a hover over a place and a drop there, the choice of the
/// menu of 놓을 때 묻기, and 보기 ▸ 설정 ▸ 끌어 놓기.
fn connect_drops(window: &MainWindow, id: WindowId) {
    window.on_drop_check(move |data, place, s, i| {
        with(id, |c| c.drop_check(&data, place, s, i)).unwrap_or(DragAction::None)
    });
    window.on_drop_items(move |data, place, s, i| {
        with(id, |c| c.drop_items(&data, place, s, i)).unwrap_or(DragAction::None)
    });
    window.on_drop_menu_chosen(move |name| drop_menu_chosen(&name, id));
    window.on_drag_default_chosen(move |choice| {
        if let Some(default) = ui_bridge::drag_default_of(choice) {
            with(id, |c| {
                c.update(|state| {
                    state.set_drag_default(default);
                    Vec::new()
                });
            });
        }
    });
    // 머무르면 열기 (DND-08) and the lists that scroll under a drag.
    window.on_drag_ended(move || {
        with(id, Controller::drag_gone);
    });
    window.on_drag_hovers_nothing(move || {
        with(id, |c| c.spring.stop());
    });
    window.global::<DragPointer<'_>>().on_moved_under(move || {
        // After the step of the list is drawn, outside Slint's timer.
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(id, Controller::hover_again);
        });
    });
}

/// The callbacks of the pattern window (선택 패턴): its text, its syntax, its case, whether it
/// adds to the selection, and its 확인.
fn connect_pattern(window: &MainWindow, id: WindowId) {
    window.on_pattern_edited(move |text| {
        with(id, |c| c.update(|state| state.pattern_edited(&text)));
    });
    window.on_pattern_syntax(move |regex| {
        with(id, |c| c.update(|state| state.pattern_syntax(regex)));
    });
    window.on_pattern_case(move |ignore| {
        with(id, |c| c.update(|state| state.pattern_case(ignore)));
    });
    window.on_pattern_mode(move |add| {
        with(id, |c| {
            c.update(|state| {
                state.pattern_mode(add);
                Vec::new()
            });
        });
    });
    window.on_pattern_accepted(move |text| {
        with(id, |c| c.update(|state| state.pattern_confirmed(&text)));
    });
}

/// The callbacks of the search window (찾기…): the text of a field, a choice, 조건 지우기 and 찾기.
fn connect_search(window: &MainWindow, id: WindowId) {
    let change = move |change: &dyn Fn(&mut AppState)| {
        with(id, |c| {
            c.update(|state| {
                change(state);
                Vec::new()
            });
        });
    };
    window.on_search_edited(move |field, text| {
        let field = usize::try_from(field).ok();
        if let Some(field) = field.and_then(|at| SearchField::ALL.get(at)) {
            change(&|state| state.search_edited(*field, &text));
        }
    });
    window.on_search_chosen(move |name, value| {
        let at = usize::try_from(value).unwrap_or(0);
        let on = value != 0;
        let offer = match name.as_str() {
            "offer-up" => Some(OfferKey::Up),
            "offer-down" => Some(OfferKey::Down),
            "offer-take" => Some(OfferKey::Take(at)),
            "offer-close" => Some(OfferKey::Close),
            _ => None,
        };
        if let Some(key) = offer {
            change(&|state| state.search_offer(key));
            return;
        }
        change(&|state| {
            state.search_changed(|form| match name.as_str() {
                "label" => form.label = SearchLabel::all().nth(at).unwrap_or_default(),
                "name-by" => form.name_by = SEARCH_NAMES.get(at).copied().unwrap_or_default(),
                "content-regex" => form.content_regex = on,
                "match-case" => form.match_case = on,
                "kind" => form.kind = SearchKind::ALL.get(at).copied().unwrap_or_default(),
                "by-created" => form.by_created = on,
                "readonly" => form.readonly = on,
                "hidden" => form.hidden = on,
                "system" => form.system = on,
                _ => {}
            });
        });
    });
    window.on_search_composed(move |letters, at| {
        let at = usize::try_from(at).unwrap_or(0);
        change(&|state| state.search_composed(&letters, at));
    });
    window.on_search_cleared(move || change(&AppState::search_cleared));
    window.on_search_accepted(move || {
        with(id, |c| c.update(AppState::search_confirmed));
    });
}

/// The callbacks of the properties window: an algorithm chosen, the 중지 of the count and of
/// the checksums, 복사 of a row's checksum, the field 비교 and OS 속성 창 열기; and the menu of
/// the apps that can open a file.
fn connect_properties(window: &MainWindow, id: WindowId) {
    window.on_properties_algorithm(move |number| {
        with(id, |c| c.update(|state| state.choose_algorithm(number)));
    });
    window.on_properties_stop(move || {
        with(id, |c| c.update(AppState::stop_count));
    });
    window.on_properties_stop_hashes(move || {
        with(id, |c| c.update(AppState::stop_hashes));
    });
    window.on_properties_copy(move |row| {
        with(id, |c| c.update_at(row, AppState::copy_checksum));
    });
    window.on_properties_compare(move |text| {
        with(id, |c| {
            c.update(|state| {
                state.compare_edited(&text);
                Vec::new()
            });
        });
    });
    window.on_properties_system(move || {
        with(id, |c| c.update(AppState::system_properties_of_window));
    });
    window.on_open_with_chosen(move |index| {
        with(id, |c| c.update_at(index, AppState::open_with_chosen));
    });
}

/// The callbacks of quick look (VIEW-01): its keys, which go nowhere else, and its close button
/// and the click beside it.
fn connect_quick_look(window: &MainWindow, id: WindowId) {
    window.on_quick_look_key(move |text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        if let Some(key) = keys::quick_look_key(&text, mods, Os::CURRENT) {
            with(id, |c| c.update(|state| state.quick_look_key(key)));
        }
    });
    window.on_quick_look_closed(move || {
        with(id, |c| {
            c.update(|state| {
                state.close_quick_look();
                Vec::new()
            });
        });
    });
}

/// The callbacks of the panes' views (NAV-07, NAV-08, NAV-10): the order, the columns of 자세히
/// and the 보기 menu's commands for a folder's view.
fn connect_view(window: &MainWindow, id: WindowId) {
    window.on_sort(move |s, column, then| {
        if let Some(key) = ui_bridge::sort_key(column) {
            with(id, |c| c.update(|state| state.sort_by(side(s), key, then)));
        }
    });
    window.on_sort_then(move |s, column| {
        let key = ui_bridge::sort_key(column);
        with(id, |c| c.update(|state| state.sort_then(side(s), key)));
    });
    window.on_column_toggled(move |s, column| {
        if let Some(column) = Column::from_number(column) {
            with(id, |c| {
                c.update(|state| state.toggle_column(side(s), column));
            });
        }
    });
    window.on_column_moved(move |s, from, slot| {
        if let (Some(from), Some(slot)) = (index(from), index(slot)) {
            with(id, |c| {
                c.update(|state| state.move_column(side(s), from, slot));
            });
        }
    });
    window.on_column_resized(move |s, column, width| {
        let width = whole_width(width);
        if let Some(column) = Column::from_number(column) {
            with(id, |c| {
                c.update(|state| state.set_column_width(side(s), column, width));
            });
        }
    });
    window.on_column_texts(move |s, column, first, count| {
        let (Some(column), Some(first), Some(count)) =
            (Column::from_number(column), index(first), index(count))
        else {
            return SharedString::new();
        };
        with(id, |c| c.panes[side(s)].column_texts(column, first, count))
            .unwrap_or_default()
            .into()
    });
    window.on_view_command(move |s, name| {
        let side = side(s);
        with(id, |c| match name.as_str() {
            "folders-first" => c.update(|state| state.toggle_folders_first(side)),
            "apply-below" => c.update(|state| state.apply_view_to_subfolders(side)),
            "reset-view" => c.update(|state| state.reset_view(side)),
            // The strip above a list of what is below the folder.
            "deep-stop" => c.update(|state| state.deep_stop(side)),
            "deep-folders" => c.update(|state| state.deep_folders(side)),
            "deep-by-folder" => c.update(|state| state.deep_by_folder(side)),
            "deep-close" => c.update(|state| state.deep_close(side)),
            "deep-change" => c.update(|state| state.deep_change(side)),
            // The button of the status line.
            "sizes-stop" => c.sums_chosen(side, "stop"),
            // "focus-size" (the slider takes the keys) is the window's alone.
            _ => {}
        });
    });
    // The thumbnail view's size slider (NAV-06): a drag, a click on its rail, its keys.
    window.on_thumb_size_changed(move |s, size| {
        with(id, |c| c.thumb_slider(side(s), size));
    });
    window.on_size_key(move |text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        with(id, |c| c.size_key(&text, mods)).unwrap_or(false)
    });
}

/// A width from Slint as whole logical pixels (0 for one that is not a width).
fn whole_width(width: f32) -> u32 {
    let rounded = width.round();
    if rounded.is_finite() && rounded >= 0.0 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the cast saturates, and a column is clamped to a few hundred pixels"
        )]
        let whole = rounded as u32;
        whole
    } else {
        0
    }
}

/// The callbacks of the address bar (NAV-03): the `›` of a piece of a path row and its list of
/// folders, and the completion list of a path field.
fn connect_address(window: &MainWindow, id: WindowId) {
    window.on_subfolders_clicked(move |s, i| {
        with(id, |c| {
            c.update_at(i, |state, i| state.open_subfolders(side(s), i));
        });
    });
    window.on_subfolder_chosen(move |i| {
        with(id, |c| c.update_at(i, AppState::choose_subfolder));
    });
    window.on_subfolders_dismissed(move || {
        with(id, Controller::close_subfolders);
    });
    window.on_path_edited(move |s, text| {
        with(id, |c| c.update(|state| state.path_edited(side(s), &text)));
    });
    window.on_completion_step(move |s, delta| {
        let delta = if delta < 0 { -1 } else { 1 };
        with(id, |c| {
            c.update(|state| state.completion_step(side(s), delta));
        });
    });
    window.on_path_completed(move |s, text| {
        with(id, |c| c.complete_path(side(s), &text))
            .unwrap_or_default()
            .into()
    });
    window.on_completion_chosen(move |s, i| {
        with(id, |c| {
            c.update_at(i, |state, i| state.choose_completion(side(s), i));
        });
    });
    window.on_completion_dismissed(move |s| {
        with(id, |c| {
            c.update(|state| {
                state.dismiss_completion(side(s));
                Vec::new()
            });
        });
    });
}

/// The callbacks of the panes' tab bars: a press, the close button, the new tab button, a
/// tab's menu, and a drag of a tab.
fn connect_tabs(window: &MainWindow, id: WindowId) {
    window.on_tab_selected(move |s, i| {
        with(id, |c| c.press_tab(side(s), i));
    });
    window.on_tab_closed(move |s, i| {
        with(id, |c| {
            c.update_at(i, |state, i| state.close_tab(side(s), i));
        });
    });
    window.on_tab_added(move |s| {
        with(id, |c| c.update(|state| state.add_tab(side(s))));
    });
    window.on_tab_command(move |s, i, name| {
        with(id, |c| {
            c.update_at(i, |state, i| tab_command(state, side(s), i, &name));
        });
    });
    window.on_tab_move_check(move |data, s, slot| {
        with(id, |c| c.tab_move_check(&data, side(s), slot)).unwrap_or(TabDrop::Refused)
    });
    window.on_tab_move_dropped(move |data, s, slot| {
        with(id, |c| c.tab_move_dropped(&data, side(s), slot)).unwrap_or(false)
    });
}

/// Carries out the item `name` of the menu of tab `index` of pane `side` (or of the 보기 menu's
/// 탭 items, for the tab the active pane shows).
fn tab_command(state: &mut AppState, side: usize, index: usize, name: &str) -> Vec<Effect> {
    match name {
        "close" => state.close_tab(side, index),
        "close-others" => state.close_other_tabs(side, index),
        "close-right" => state.close_tabs_right(side, index),
        "duplicate" => state.duplicate_tab(side, index),
        "pin" => state.toggle_pin(side, index),
        "move-other" => state.move_tab_to_other(side, index),
        "move-left" => state.shift_tab(side, index, -1),
        "move-right" => state.shift_tab(side, index, 1),
        "reopen" => state.reopen_tab(side),
        _ => Vec::new(),
    }
}

/// Asks on a worker thread which of `paths`, the items of a delete, are where there is a trash,
/// then tells the state of the window `id` ([`AppState::trash_checked`]).
fn check_trash(id: WindowId, paths: Vec<VPath>) {
    spawn_worker(id, "rf-ui-trash", move || {
        let (with_trash, without) = by_trash(paths, rf_platform::trash_supported);
        post(id, move |c| {
            c.update(|state| state.trash_checked(with_trash, without));
        });
    });
}

/// Looks on a worker thread at which of the `folders` (recent ones and favorites) are folders
/// still, then tells the state ([`AppState::folders_checked`]).
fn check_folders(folders: Vec<VPath>, id: WindowId) {
    spawn_worker(id, "rf-ui-recent", move || {
        // A look that panics still answers (with nothing found), or no further look would
        // ever start.
        let found: Vec<(VPath, bool)> =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                folders
                    .into_iter()
                    .map(|folder| {
                        let there = is_folder(&folder);
                        (folder, there)
                    })
                    .collect()
            }))
            .unwrap_or_default();
        post(id, move |c| {
            c.update(|state| state.folders_checked(&found));
        });
    });
}

/// Lists the folder `path` of the tab that shows generation `generation` again `after` a while.
fn reload_later(id: WindowId, generation: u64, path: VPath, after: Duration) {
    slint::Timer::single_shot(after, move || {
        with(id, |c| {
            c.update(|state| state.reload_due(generation, &path, Instant::now()));
        });
    });
}

/// Looks on a worker thread at which of the `sources` another app's drag dropped on the list of
/// favorites are folders (a link to one counts), then tells the state
/// ([`AppState::folders_kept`]), which keeps those. The UI thread never looks at them.
fn keep_dropped(generation: u64, sources: Vec<VPath>, index: Option<usize>, id: WindowId) {
    spawn_worker(id, "rf-ui-keep", move || {
        let (folders, others): (Vec<VPath>, Vec<VPath>) = sources.into_iter().partition(is_folder);
        post(id, move |c| {
            c.update(|state| state.folders_kept(generation, folders, !others.is_empty(), index));
        });
    });
}

/// Whether `path` is a local folder, or a link to one (`std::fs::metadata` follows links).
fn is_folder(path: &VPath) -> bool {
    path.as_local()
        .is_some_and(|path| std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()))
}

/// The group of recent folders as the sidebar of tree `tree` shows it: each folder by its name,
/// with the name of the folder it is in beside it, dim when a worker found it gone, and marked
/// when the pane the tree follows shows it.
fn recent_block(state: &AppState, tree: usize) -> RecentBlock {
    let shown = state.panes()[state.tree_pane(tree)].active_tab().location();
    RecentBlock {
        folded: state.recent_folded(),
        folders: state
            .recent_folders()
            .iter()
            .map(|folder| RecentFolder {
                label: folder_label(folder),
                place: folder
                    .parent()
                    .map(|parent| folder_label(&parent))
                    .unwrap_or_default(),
                missing: state.is_missing(folder),
                selected: folder == shown,
            })
            .collect(),
        missing_favorites: state
            .places()
            .iter()
            .filter(|place| place.kind.is_favorite() && state.is_missing(&place.path))
            .map(|place| place.path.clone())
            .collect(),
    }
}

/// The name of the folder `hover` would put the items into, as the words beside the pointer
/// show it; empty where no folder takes them.
fn hover_folder(hover: &Hover) -> String {
    match hover {
        Hover::Takes(offer) => folder_label(&offer.folder),
        Hover::Collects { name } | Hover::Gives { name, .. } => name.clone(),
        Hover::Refused(_)
        | Hover::NoPaths
        | Hover::Keeps { .. }
        | Hover::NoKeep(_)
        | Hover::Converts
        | Hover::NoConvert(_)
        | Hover::Nothing => String::new(),
    }
}

/// What shows beside the pointer of a drag over a place that makes `hover` of it, with `folder`
/// for the folder's name: what a drop does, or why it does nothing there (DND-03).
fn hover_words(hover: &Hover, folder: &str) -> String {
    match hover {
        Hover::Takes(offer) => words::drop_badge(offer.choice, folder),
        Hover::Collects { .. } => words::drop_collects(folder),
        Hover::Gives { what, .. } => words::drop_gives(Said::of(what), folder),
        Hover::Refused(validity) => words::drop_refused(*validity),
        Hover::NoPaths => words::drop_no_paths().to_owned(),
        Hover::Keeps { .. } => words::drop_keeps().to_owned(),
        Hover::NoKeep(Unkept::Files) => words::drop_only_folders().to_owned(),
        // The keys ask for a link, which the list of favorites does not make: it takes folders
        // as additions only.
        Hover::NoKeep(Unkept::Link) => words::drop_favorites_no_links().to_owned(),
        Hover::Converts => words::drop_converts().to_owned(),
        Hover::NoConvert(why) => words::not_converted(*why).to_owned(),
        Hover::Nothing => String::new(),
    }
}

/// What the system shows under its drag image for `hover` (Windows' drop description, as File
/// Explorer writes its own): the words beside the pointer with `%1`, the system's placeholder,
/// for the folder, whose name goes as the insert, which the system never reads for `%1`.
fn system_hint(hover: &Hover) -> DropHint {
    DropHint {
        message: hover_words(hover, "%1"),
        insert: hover_folder(hover),
    }
}

/// Tells why a drag of rows that left the window did not go on as the system's drag, where a
/// developer or a report of a user sees it; the drag is over.
#[expect(
    clippy::print_stderr,
    reason = "the app has no log of its own yet; Slint's own messages go to the same place"
)]
fn log_drag_out_failed(error: &std::io::Error) {
    eprintln!("the drag could not go out of the window: {error}");
}

/// What a drop whose `effects` these are did, for the drag it ended: the mode of the transfer
/// they submit, or `none` (a notice, the menu of 놓을 때 묻기, nothing).
fn dropped_action(effects: &[Effect]) -> DragAction {
    match dropped_effect(effects) {
        Some(DropEffect::Copy) => DragAction::Copy,
        Some(DropEffect::Move) => DragAction::Move,
        Some(DropEffect::Link) => DragAction::Link,
        None => DragAction::None,
    }
}

/// A finger on the screen: it arms, moves and ends a long press. True when the release of a
/// press whose menu opened must not reach Slint.
fn winit_touch(
    window: &slint::Window,
    touch: &slint::winit_030::winit::event::Touch,
    id: WindowId,
) -> bool {
    let at = touch
        .location
        .to_logical::<f32>(f64::from(window.scale_factor()));
    let spot = Spot::new(at.x, at.y);
    let finger = touch.id;
    match touch.phase {
        TouchPhase::Started => {
            with(id, |c| {
                c.pointer.set(Some(WindowPoint { x: at.x, y: at.y }));
                // A finger down is a new press, whatever the last one left.
                c.press_reset();
                if c.fingers_changed(true) > 1 {
                    c.press_cancel();
                } else {
                    c.press_began(spot, Some(finger));
                }
            });
            false
        }
        TouchPhase::Moved => {
            with(id, |c| {
                c.pointer.set(Some(WindowPoint { x: at.x, y: at.y }));
                if c.is_press_finger(finger) {
                    c.press_moved(spot);
                }
            });
            false
        }
        TouchPhase::Ended | TouchPhase::Cancelled => with(id, |c| {
            let mine = c.is_press_finger(finger);
            c.fingers_changed(false);
            mine && c.press_released()
        })
        .unwrap_or(false),
    }
}

/// A mouse button: the left one arms and ends a long press, the right one has its menu, the
/// fourth and fifth go back and forward. True when Slint must not see the event.
fn winit_mouse_button(state: ElementState, button: MouseButton, id: WindowId) -> bool {
    match (state, button) {
        (ElementState::Pressed, MouseButton::Left) => {
            with(id, |c| {
                c.left_down.set(true);
                // Every left press forgets the last one, on a list or not.
                c.press_reset();
                if let Some(at) = c.pointer.get() {
                    c.press_began(Spot::new(at.x, at.y), None);
                }
            });
            false
        }
        (ElementState::Pressed, MouseButton::Right) => {
            with(id, Controller::press_cancel);
            with(id, Controller::right_button_pressed).unwrap_or(false)
        }
        // The mouse's fourth and fifth buttons: the active pane's Back and Forward, or the close
        // of the menu the app draws when it shows.
        (ElementState::Pressed, MouseButton::Back | MouseButton::Forward) => {
            with(id, |c| {
                c.press_cancel();
                c.mouse_nav(button == MouseButton::Back);
            });
            true
        }
        (ElementState::Pressed, _) => {
            // The middle button, or any other: not a long press.
            with(id, Controller::press_cancel);
            false
        }
        (ElementState::Released, MouseButton::Left) => {
            let opened = with(id, |c| {
                c.left_down.set(false);
                c.press_released()
            })
            .unwrap_or(false);
            // Once Slint has taken the release: its drop, or the end of the drag.
            slint::Timer::single_shot(Duration::ZERO, move || {
                with(id, Controller::left_button_released);
            });
            // The release of a press whose menu opened: Slint was told already.
            opened
        }
        // The release of the fourth and fifth buttons goes no further than their press did: it
        // could end the grab of a left press that is held.
        (ElementState::Released, MouseButton::Back | MouseButton::Forward) => true,
        (ElementState::Released, _) => false,
    }
}

/// Looks at the events of the window's winit window before Slint does, and passes each on: the
/// modifier keys, which Slint's drop events do not tell and a drop's action follows
/// ([`Controller::modifiers_changed`]); the end of a drag over the window, which Slint does
/// not tell when the row the drag started on is gone (a folder that opened under it, DND-08) or
/// when the pointer is past the window's edges ([`Controller::drag_gone`]); the pointer that
/// left the window, which Slint is told of itself when it would not hear it
/// ([`Controller::pointer_left`]); a drag of rows that
/// goes past the window's edges, which goes on as the system's drag (DND-05 보내기,
/// [`Controller::pointer_outside`]), and the left button it needs held; the files another
/// app dropped on the window, where winit's own drop target takes them (X11, macOS's title bar:
/// [`Controller::file_dropped`]; nothing shows while they hover, `HoveredFile`, since winit
/// tells neither where nor the keys); where the pointer was last, for the menu of a drop that
/// asks without telling where it was; and a right press, which Slint then never sees when it
/// ends a drag of rows or comes while the left button is down (no menu shows then), or when it
/// shows Windows' own menu in the place of the app's (OPS-05,
/// [`Controller::right_button_pressed`]); and the wheel with Ctrl (macOS ⌘) and a trackpad's
/// pinch, which step the icon size of the pane under the pointer (COMP-04): the wheel then does
/// not scroll the list. While the menu the app draws shows over the window, none of them acts
/// on it, as while a dialog shows (`drops-blocked`, [`Controller::app_menu_shows`]): the press
/// that closes the menu does nothing else.
fn watch_winit_events(window: &MainWindow, id: WindowId) {
    let mut held = HeldKeys::default();
    let mut composed = Composed::default();
    window.window().on_winit_window_event(move |window, event| {
        held.before(window, event);
        if composed.before(window, event) {
            return EventResult::PreventDefault;
        }
        if pressed_by_user(event) {
            windows::user_pressed();
            with(id, Controller::light_used);
        }
        match event {
            WinitEvent::HoveredFileCancelled => {
                with(id, Controller::outside_leave);
            }
            WinitEvent::DroppedFile(path) => {
                let path = path.clone();
                with(id, |c| c.file_dropped(path));
            }
            WinitEvent::ModifiersChanged(modifiers) => winit_modifiers(modifiers.state(), id),
            WinitEvent::MouseWheel { delta, .. } => {
                // The list moves under a press that waits: it is no long press of that row.
                with(id, Controller::press_cancel);
                with(id, Controller::light_used);
                let (lines, pixels) = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (Some(f64::from(*y)), 0.0),
                    MouseScrollDelta::PixelDelta(at) => {
                        (None, at.y / f64::from(window.scale_factor()))
                    }
                };
                if with(id, |c| c.zoom_wheel(lines, pixels)).unwrap_or(false) {
                    return EventResult::PreventDefault;
                }
            }
            WinitEvent::PinchGesture { delta, phase, .. } => {
                let (delta, started) = (*delta, *phase == TouchPhase::Started);
                with(id, |c| c.zoom_pinch(delta, started));
            }
            // A swipe of two fingers (winit tells it on iOS alone; on desktops it stays idle).
            WinitEvent::PanGesture { delta, phase, .. } => {
                let dx = delta.x / window.scale_factor();
                let started = *phase == TouchPhase::Started;
                let ended = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
                with(id, |c| c.swipe(dx, started, ended));
            }
            // A key ends a long press that waits.
            WinitEvent::KeyboardInput {
                event: key_event, ..
            } if key_event.state == ElementState::Pressed => {
                with(id, Controller::press_cancel);
            }
            WinitEvent::Focused(false) => {
                with(id, Controller::press_focus_lost);
                with(id, |c| c.light_in_front(false));
            }
            // The trash cannot be watched: it is listed again as the window comes to the front.
            // The theme of the system's setting is looked at again then too: the system does
            // not always tell the window that high contrast turned on or off.
            WinitEvent::Focused(true) => window_focused(id),
            // Slint knows only after this that the window is no longer minimized, and the light asks
            // it.
            WinitEvent::Resized(_) | WinitEvent::Occluded(false)
                if with(id, Controller::is_lit).unwrap_or(false) =>
            {
                post(id, Controller::follow_light);
            }
            // The settings keep the window's place (LAY-07).
            WinitEvent::Moved(at) => {
                let corner = (at.x, at.y);
                with(id, |c| c.window_moved(corner));
            }
            WinitEvent::Touch(touch) => {
                if winit_touch(window, touch, id) {
                    return EventResult::PreventDefault;
                }
            }
            WinitEvent::CursorLeft { .. } => {
                with(id, |c| {
                    c.press_cancel();
                    c.pointer_left();
                });
            }
            WinitEvent::CursorMoved { position, .. }
                if ui_bridge::outside_window(*position, window.size()) =>
            {
                with(id, |c| {
                    c.press_cancel();
                    c.pointer_outside();
                });
            }
            WinitEvent::CursorMoved { position, .. } => {
                let at = position.to_logical::<f32>(f64::from(window.scale_factor()));
                with(id, |c| {
                    c.pointer.set(Some(WindowPoint { x: at.x, y: at.y }));
                    c.press_moved(Spot::new(at.x, at.y));
                });
            }
            WinitEvent::MouseInput { state, button, .. }
                if winit_mouse_button(*state, *button, id) =>
            {
                return EventResult::PreventDefault;
            }
            // Pictures and icons of another size are needed, once the window has the scale.
            WinitEvent::ScaleFactorChanged { .. } => post(id, Controller::redraw),
            _ => {}
        }
        EventResult::Propagate
    });
}

/// Whether `event` is the user's own press in a window: a mouse button, a finger, or a key that
/// winit did not make up for the keys held as the window took the keyboard.
fn pressed_by_user(event: &WinitEvent) -> bool {
    match event {
        WinitEvent::MouseInput { state, .. } => *state == ElementState::Pressed,
        WinitEvent::KeyboardInput {
            event,
            is_synthetic,
            ..
        } => !is_synthetic && event.state.is_pressed(),
        WinitEvent::Touch(touch) => touch.phase == TouchPhase::Started,
        _ => false,
    }
}

/// The callbacks of the destination picker.
fn connect_pick(window: &MainWindow, id: WindowId) {
    window.on_pick_target_clicked(move |i| {
        with(id, |c| c.update_at(i, AppState::pick_clicked));
    });
    window.on_pick_step(move |delta| {
        let delta = if delta < 0 { -1 } else { 1 };
        with(id, |c| c.update(|state| state.pick_step(delta)));
    });
    window.on_pick_enter(move || {
        with(id, |c| c.update(AppState::pick_enter));
    });
    window.on_pick_confirmed(move || {
        with(id, |c| c.update(AppState::pick_confirmed));
    });
    window.on_pick_mode(move |is_move| {
        let mode = if is_move {
            TransferMode::Move
        } else {
            TransferMode::Copy
        };
        with(id, |c| {
            c.update(|state| {
                state.pick_mode(mode);
                Vec::new()
            });
        });
    });
    window.on_pick_policy(move |i| {
        if let Some(&policy) = index(i).and_then(|i| POLICIES.get(i)) {
            with(id, |c| {
                c.update(|state| {
                    state.pick_policy(policy);
                    Vec::new()
                });
            });
        }
    });
    window.on_pick_follow_links_toggled(move || {
        with(id, |c| {
            c.update(|state| {
                state.pick_follow_links_toggled();
                Vec::new()
            });
        });
    });
    window.on_pick_filter_edited(move |text| {
        with(id, |c| c.update(|state| state.pick_filter(&text)));
    });
    window.on_pick_path_edited(move |text| {
        with(id, |c| c.update(|state| state.pick_path_edited(&text)));
    });
    window.on_pick_path_completed(move |text| {
        with(id, |c| c.pick_complete_path(&text))
            .unwrap_or_default()
            .into()
    });
    window.on_pick_key(move |text, ctrl, shift, alt, meta| {
        let mods = Mods {
            ctrl,
            shift,
            alt,
            meta,
        };
        with(id, |c| c.pick_key(&text, mods)).unwrap_or(false)
    });
    window.on_pick_path_entered(move |text| {
        with(id, |c| c.update(|state| state.pick_path_entered(&text)));
    });
    window.on_pick_tree_clicked(move |i| {
        with(id, |c| c.update_at(i, AppState::pick_tree_clicked));
    });
    window.on_pick_tree_toggled(move |i| {
        with(id, |c| c.update_at(i, AppState::pick_tree_toggled));
    });
    window.on_pick_new_folder(move || {
        with(id, |c| c.update(AppState::pick_new_folder));
    });
}

/// The job panel's models, which both of its places show (the main window, under its panes,
/// and the window the panel has to itself), with what goes with them.
#[derive(Default)]
struct PanelPlace {
    /// The rows of the jobs a worker has taken up, and of those that wait.
    rows: Rc<VecModel<JobRowView>>,
    queue: Rc<VecModel<JobRowView>>,
    /// The lines of 최근 완료.
    recent: Rc<VecModel<RecentRowView>>,
    /// The rows of 되돌리기 기록.
    history: Rc<VecModel<HistoryRowView>>,
    /// What the panel shows besides its rows, as last shown ([`PanelHost::show_panel`]).
    shown: RefCell<PanelShown>,
    /// The window the job panel has to itself (LAY-09), once it was asked for; hidden while
    /// the panel shows under the panes.
    window: RefCell<Option<JobWindow>>,
    /// Takes a sample of the running jobs' speeds every second, while jobs are under way.
    speed_timer: slint::Timer,
    /// A window opened over the main window at the last redraw
    /// ([`Controller::bring_dialog_forward`]).
    dialog_opened: Cell<bool>,
    /// What is asked of the window system about the panel's own window.
    calls: Cell<WindowCalls>,
    /// Which show of the panel's own window it is: the window system's answer for an earlier
    /// one is let go ([`Controller::job_window_owned`]).
    show: Cell<u64>,
    /// The panel's own window belongs to the main window, as the window system answered at its
    /// last show ([`Controller::job_window_owned`]): it stays above the main window and opened
    /// without the keyboard.
    owned: Cell<bool>,
    /// Until when the panel's own window, owned, gives the keys back to the main window when
    /// the system gives them to it: once, for the system that gives a new window the keys after
    /// the app's answer (X11's window managers, as they get to it). Not when the focus is a
    /// click's ([`Controller::job_window_hand_back`]).
    hand_back: Cell<Option<Instant>>,
    /// The user pressed a mouse button or a key in the panel's own window since its last show
    /// ([`Controller::job_window_touched`]): the keys are where the user put them, and the
    /// window system's answer, however late, leaves them there.
    touched: Cell<bool>,
    /// The size and place of the panel's own window, as the window system told them at its
    /// moves and resizes (module `persist`): what the settings keep of them, and where the
    /// window opens again (LAY-09). One for every window: the app has one such window, which
    /// moves from a window that closes to one that stays.
    kept: Rc<RefCell<WindowKept>>,
    /// The screens the event loop told of as it started ([`Controller::place_window`]), for
    /// the panel's own window to open on while the main window is not made yet; `None` before.
    screens: RefCell<Option<Vec<Screen>>>,
}

impl PanelPlace {
    /// The panel's places, its own window to open where `kept` says, which every window shares:
    /// the app has one such window.
    fn new(kept: Rc<RefCell<WindowKept>>) -> PanelPlace {
        PanelPlace {
            kept,
            ..PanelPlace::default()
        }
    }
}

/// How long after the window system's answer the panel's own window, owned, gives back the keys
/// the system gives it ([`PanelPlace::hand_back`]): a window manager gives a new window the keys
/// as it gets to it, well within this. A click into the window (its press comes with its focus)
/// or F6, within it or later, is the user's.
const HAND_BACK: Duration = Duration::from_secs(1);

/// What the controller asks the window system about the job panel's own window (LAY-09): the
/// system's calls in the app; the tests, which have no window system, put stand-ins here.
#[derive(Clone, Copy)]
struct WindowCalls {
    /// Asks for the panel's window to be the main window's
    /// ([`rf_platform::window::set_owner_then`]); the answer goes to the [`Told`], at once or
    /// later, from another thread (X11's worker). Never waits.
    set_owner: fn(&JobWindow, &MainWindow, Told),
    /// Brings the main window to the front, with the keyboard.
    focus: fn(&MainWindow),
    /// Whether the panel's window has the keyboard.
    has_keys: fn(&JobWindow) -> bool,
    /// Takes the panel's window's own button off the taskbar (Windows; nothing elsewhere).
    leave_taskbar: fn(&JobWindow),
    /// Hands work to the UI thread, to run on the controller of the window there ([`post`]):
    /// the way the answer of `set_owner` comes back from the thread that tells it, and what a
    /// worker finds out for the labels of a list that shows already ([`stickers`]).
    post: fn(WindowId, Posted),
}

/// Work for the controller that another thread hands to the UI thread ([`WindowCalls::post`]).
type Posted = Box<dyn FnOnce(&Controller) + Send>;

/// Carries a drag of rows on out of the window as the system's drag (`rf_platform::dnd::drag_out`,
/// [`Controller::drag_leaves`]): the system's call in the app; the tests, which have no system's
/// drag, put a stand-in here.
type SystemDrag =
    fn(Owner, &[PathBuf], Effects, u64, Box<dyn FnOnce(Option<DropEffect>)>) -> std::io::Result<()>;

impl Default for WindowCalls {
    fn default() -> WindowCalls {
        WindowCalls {
            set_owner: owned_by,
            focus: focus_main,
            has_keys: job_has_keys,
            leave_taskbar,
            post: post_to_ui,
        }
    }
}

/// Hands `work` to the UI thread ([`post`]).
fn post_to_ui(id: WindowId, work: Posted) {
    post(id, work);
}

/// Asks for the job panel's own window `own` to be the main window `main`'s, by the window
/// system ([`rf_platform::window::set_owner_then`]), the answer to `told`; `Unsupported` at once
/// for windows of another backend than winit's (the tests') and for windows the window system
/// has not made yet.
fn owned_by(own: &JobWindow, main: &MainWindow, told: Told) {
    let mut told = Some(told);
    own.window().with_winit_window(|child| {
        main.window().with_winit_window(|owner| {
            if let Some(told) = told.take() {
                rf_platform::window::set_owner_then(child, owner, told);
            }
        })
    });
    if let Some(told) = told {
        told(Err(WindowError::Unsupported));
    }
}

/// Whether the job panel's own window `own` has the keyboard; never for a window of another
/// backend than winit's (the tests').
fn job_has_keys(own: &JobWindow) -> bool {
    own.window()
        .with_winit_window(slint::winit_030::winit::window::Window::has_focus)
        .unwrap_or(false)
}

/// Takes the job panel's own window `own`, owned, off the taskbar: winit gives every window
/// `WS_EX_APPWINDOW`, which keeps an owned window's button, and its own call takes the button
/// away (`ITaskbarList::DeleteTab`). At each show, as the shell may give the button back as the
/// window shows again.
#[cfg(windows)]
fn leave_taskbar(own: &JobWindow) {
    use slint::winit_030::winit::platform::windows::WindowExtWindows;
    own.window()
        .with_winit_window(|window| window.set_skip_taskbar(true));
}

/// Nothing to do: Dock and window lists show the panel's window as the system has it.
#[cfg(not(windows))]
fn leave_taskbar(_: &JobWindow) {}

/// Whether `window`'s winit window is there, once winit has made it (it makes a window as its
/// event loop turns, after the show); never for a window of another backend than winit's. The
/// winit window is let go before this returns.
async fn made(window: &slint::Window) -> bool {
    window.winit_window().await.is_ok()
}

/// Brings the main window `main` to the front, with the keyboard; nothing for a window of
/// another backend than winit's (the tests').
fn focus_main(main: &MainWindow) {
    main.window()
        .with_winit_window(slint::winit_030::winit::window::Window::focus_window);
}

/// What the job panel shows besides the rows of its models, in either of its places.
#[derive(Clone, Debug, Default, PartialEq)]
struct PanelShown {
    /// The head of 최근 완료, with how many jobs it lists ([`words::recent_head`]); empty while
    /// it lists none.
    recent_title: SharedString,
    /// 최근 완료 shows its lines.
    recent_open: bool,
    /// The head of 되돌리기 기록, empty while the history holds nothing; whether its rows show;
    /// and how many of them are heads.
    history_title: SharedString,
    history_open: bool,
    history_heads: i32,
    /// The line and the button of the keyboard cursor; -1 for none.
    line: i32,
    button: i32,
}

/// A window that shows the job panel: the main window, under its panes, and the window the
/// panel has to itself (LAY-09). Both name the panel's properties and callbacks alike, so one
/// set of handlers and one set of facts serve both: neither keeps anything of its own.
trait PanelHost {
    /// Connects the panel's buttons and keys to the controller of the window `id`. Each handler
    /// borrows the state only while it changes it ([`Controller::update`]).
    fn connect_panel(&self, id: WindowId);

    /// Takes the panel's models, the same for every place.
    fn take_models(&self, panel: &PanelPlace);

    /// Shows what of the panel is no model.
    fn show_panel(&self, shown: &PanelShown);
}

macro_rules! panel_host {
    ($window:ty) => {
        impl PanelHost for $window {
            fn connect_panel(&self, id: WindowId) {
                self.on_panel_key(move |text, ctrl, shift, alt, meta| {
                    let mods = Mods {
                        ctrl,
                        shift,
                        alt,
                        meta,
                    };
                    with(id, |c| c.panel_key(&text, mods)).unwrap_or(false)
                });
                self.on_job_pause(move |i| {
                    with(id, |c| c.update_at(i, |state, i| state.job_control(i, 0)));
                });
                self.on_job_resume(move |i| {
                    with(id, |c| c.update_at(i, |state, i| state.job_control(i, 1)));
                });
                self.on_job_cancel(move |i| {
                    with(id, |c| c.update_at(i, |state, i| state.job_control(i, 2)));
                });
                self.on_job_move_up(move |i| {
                    with(id, |c| c.update_at(i, |state, i| state.job_move(i, true)));
                });
                self.on_job_move_down(move |i| {
                    with(id, |c| c.update_at(i, |state, i| state.job_move(i, false)));
                });
                self.on_recent_toggled(move || {
                    with(id, |c| {
                        c.update(|state| {
                            state.recent_toggled();
                            Vec::new()
                        });
                    });
                });
                self.on_recent_cleared(move || {
                    with(id, |c| {
                        c.update(|state| {
                            state.recent_cleared();
                            Vec::new()
                        });
                    });
                });
                self.on_recent_details(move |i| {
                    with(id, |c| c.update_at(i, AppState::recent_details));
                });
                self.on_recent_save(move |i| {
                    with(id, |c| c.update_at(i, AppState::save_log_asked));
                });
                self.on_history_toggled(move || {
                    with(id, |c| {
                        c.update(|state| {
                            state.history_toggled();
                            Vec::new()
                        });
                    });
                });
                self.on_history_run(move |redo, i| {
                    with(id, |c| {
                        c.update_at(i, |state, i| state.history_run(redo, i))
                    });
                });
            }

            fn take_models(&self, panel: &PanelPlace) {
                self.set_job_rows(ModelRc::from(Rc::clone(&panel.rows)));
                self.set_job_queue(ModelRc::from(Rc::clone(&panel.queue)));
                self.set_recent_rows(ModelRc::from(Rc::clone(&panel.recent)));
                self.set_history_rows(ModelRc::from(Rc::clone(&panel.history)));
            }

            fn show_panel(&self, shown: &PanelShown) {
                self.set_recent_title(shown.recent_title.clone());
                self.set_recent_open(shown.recent_open);
                self.set_history_title(shown.history_title.clone());
                self.set_history_open(shown.history_open);
                self.set_history_heads(shown.history_heads);
                self.set_panel_line(shown.line);
                self.set_panel_button(shown.button);
            }
        }
    };
}

panel_host!(MainWindow);
panel_host!(JobWindow);

/// The question's 트레이에서 계속, and the fitting of the panes' status lines.
fn connect_report(window: &MainWindow, id: WindowId) {
    // The status lines of the panes take as many of their parts as the pane is wide.
    window
        .global::<StatusFit<'_>>()
        .on_fit(move |parts, cells| ui_bridge::fit_status(&parts, cells).into());
    window.on_confirm_alternative(move || {
        with(id, |c| c.update(AppState::confirm_alternative));
    });
}

/// The callbacks of the dialogs and the toast, and the close button.
fn connect_jobs(window: &MainWindow, id: WindowId) {
    window.on_row_menu(move |s, i| {
        with(id, |c| {
            c.update_at(i, |state, i| state.row_menu(side(s), i));
        });
    });
    // Each menu asks as it shows, on the UI thread: the look reads nothing and waits neither
    // for an app that holds the clipboard nor for the clipboard's worker.
    window
        .global::<ItemMenu<'_>>()
        .on_no_files_to_paste(move || !clipboard::holds_items());
    window.on_name_edited(move |text| {
        with(id, |c| {
            c.update(|state| {
                state.name_edited(&text);
                Vec::new()
            });
        });
    });
    window.on_name_accepted(move |text| {
        with(id, |c| c.update(|state| state.name_confirmed(&text)));
    });
    window.on_name_tabbed(move |text, backward| {
        with(id, |c| c.update(|state| state.name_tabbed(&text, backward)));
    });
    window.on_dialog_cancelled(move || {
        with(id, |c| c.update(AppState::dialog_cancelled));
    });
    window.on_confirm_accepted(move || {
        with(id, |c| c.update(AppState::confirm_accepted));
    });
    window.on_confirm_check_toggled(move || {
        with(id, |c| {
            c.update(|state| {
                state.confirm_check_toggled();
                Vec::new()
            });
        });
    });
    window.on_conflict_answered(move |choice, apply_all| {
        let choice = ui_bridge::conflict_choice(choice);
        with(id, |c| {
            c.update(|state| state.conflict_answered(choice, apply_all));
        });
    });
    window.on_error_answered(move |choice, apply_all| {
        let choice = ui_bridge::error_choice(choice);
        with(id, |c| {
            c.update(|state| state.error_answered(choice, apply_all));
        });
    });
    window.on_message_retried(move || {
        with(id, |c| c.update(AppState::failures_retried));
    });
    window.on_password_given(move |text, keep| {
        with(id, |c| c.update(|state| state.password_given(&text, keep)));
    });
    window.on_preflight_answered(move |choice| {
        with(id, |c| c.update(|state| state.preflight_answered(choice)));
    });
    window.on_recovery_chosen(move |i, run_again| {
        with(id, |c| {
            c.update_at(i, |state, i| state.recovery_chosen(i, run_again));
        });
    });
    window.on_notice_action(move |token| {
        if let Ok(token) = u64::try_from(token) {
            with(id, |c| c.update(|state| state.toast_clicked(token)));
        }
    });
    window.on_eject_note_closed(move |disk| {
        if let Ok(disk) = u64::try_from(disk) {
            with(id, |c| c.eject_note_closed(disk));
        }
    });
    window.on_notice_closed(move |token| {
        if let Ok(token) = u64::try_from(token) {
            with(id, |c| {
                c.update(|state| {
                    state.toast_closed(token);
                    Vec::new()
                });
            });
        }
    });
    // The window stays until the jobs have stopped (carry-m1-03 "quit order"); the controller
    // ends the event loop then. Without a controller nothing holds it.
    window.window().on_close_requested(move || {
        if with(id, Controller::close_requested).is_some() {
            CloseRequestResponse::KeepWindowShown
        } else {
            // The event loop runs until it is ended (`crate::run`): a hidden window does not.
            let _ = slint::quit_event_loop();
            CloseRequestResponse::HideWindow
        }
    });
}

/// Carries out the [`AppState`]'s effects for the window: the loader's tickets, the worker
/// threads, and what the screen shows.
pub struct Controller {
    /// The window's place in the app's list of windows ([`windows`]).
    id: WindowId,
    window: slint::Weak<MainWindow>,
    loader: Loader,
    /// The job engine, which every window shares.
    jobs: Jobs,
    /// `None` until the folders to start at are known.
    state: RefCell<Option<AppState>>,
    /// The engine's events and questions that came before the state; it takes them when it
    /// comes (the journal's recovery is announced at once).
    early: RefCell<Vec<Early>>,
    /// There is a program on this computer that converts sounds and videos (CONV).
    converts_media: Cell<bool>,
    /// The time zone of the dates the dialogs show, once known.
    tz: RefCell<TimeZone>,
    /// What the job panel shows, and where ([`PanelPlace`]).
    panel: PanelPlace,
    /// The dialog the screen shows, as it was last handed over, and the language's
    /// [`i18n::generation`] then: a view is set again only when it changed, so a list in it
    /// keeps its scroll position while the jobs report progress, or when the language did, so
    /// that its words are made in the new one.
    shown_modal: RefCell<Option<(DialogKind, Option<Modal>, WrittenBy)>>,
    /// The number of the item the name window names, a new one for each item, which starts the
    /// window again (`NameView.serial`: a Tab of a rename names the next item in it).
    name_serial: Cell<i32>,
    /// The number of the confirmation, the list of failed items, the jobs the last run left or
    /// the pre-flight question shown, a new one each time what it asks changes, which starts it
    /// again; not for new words alone, so that a change of the language, from this window or
    /// another, leaves the keys on the button they were on ([`same_question`]).
    dialog_serial: Cell<i32>,
    /// The lines of the visit history's menu (NAV-04), filled as it opens, and the folder each
    /// line names, by its way and its place.
    visit_rows: Rc<VecModel<VisitEntry>>,
    visit_places: RefCell<Vec<(i32, i32, TabPlace)>>,
    /// The models of the destination picker's view.
    pick: PickModels,
    /// The running loads of the tabs and the tree, by the generation of their request.
    tickets: RefCell<HashMap<u64, LoadTicket>>,
    /// Stops the looks at what jobs touched below a tab's folder ([`Effect::Recheck`]), by the
    /// generation of the tab's request.
    rechecks: RefCell<HashMap<u64, CancelToken>>,
    /// The cut each pane's rows show dimmed, and the place their names are for
    /// ([`Controller::show_cut`]).
    dimmed: RefCell<[Option<(u64, VPath, bool)>; 2]>,
    /// The sidebar's places, the roots of the tree, once found.
    places: RefCell<Vec<Place>>,
    /// The rows of the sidebar's two trees: the shared one (or the left pane's), then the
    /// right pane's.
    tree_rows: [Rc<TreeRows>; 2],
    /// The rows of the list of folders under a `›` of a path row.
    subfolder_rows: Rc<VecModel<FolderMenuRow>>,
    panes: [PaneModels; 2],
    /// The tab (its position) and the place each pane showed at the last redraw: a pane that
    /// shows another place or tab scrolls to its cursor, or its top.
    shown: RefCell<[Option<(usize, TabPlace)>; 2]>,
    /// The settings as last read or written, with the keys of a newer version: a save writes
    /// them with what the window shows then. One copy for every window ([`Shared`]).
    settings: Rc<RefCell<Settings>>,
    saver: Saver,
    /// Whether, and what, to save after a change ([`SaveLedger`]); the windows' one.
    ledger: Rc<RefCell<SaveLedger>>,
    /// Runs [`SAVE_DELAY`] after the first change since the last save, of any window.
    save_timer: Rc<slint::Timer>,
    /// Whether a failed save has been told (once is enough).
    save_failure_told: Rc<Cell<bool>>,
    /// The collections, and what writes them.
    collections: Rc<KeptCollections>,
    /// The labels and tags, and what reads and writes them.
    stickers: Rc<KeptStickers>,
    /// The disks that are being ejected: the state reads them too.
    ejects: Ejects,
    /// What has the places of the sidebar found.
    disks: Disks,
    /// Runs while the drives in the sidebar have just moved ([`disks::ROWS_SETTLE`]).
    rows_settle: slint::Timer,
    /// What has the folders of the lists counted.
    counter: Counter,
    /// The row of the sidebar that its menu opened for last, and the disk it was on.
    menu_row: RefCell<Option<(SideRow, Option<DiskHere>)>>,
    /// The id of the drag whose payload the window holds.
    shown_drag: Cell<u64>,
    /// What the item menu's 링크 만들기 ▸ holds: set again only when it changed, so that a menu
    /// that is open is not made anew at every redraw.
    shown_links: Cell<LinkFacts>,
    /// The time of a drag's rest on a place, which then opens (머무르면 열기, DND-08).
    spring: Spring,
    /// The files winit told were dropped on the window, until the next turn of the event loop
    /// takes all of one drop at once ([`Controller::file_dropped`]).
    dropped_files: RefCell<Vec<PathBuf>>,
    /// Where in the window the pointer was last, as winit told.
    pointer: Cell<Option<WindowPoint>>,
    /// The window's drop target for the system's drags, on the window's handle of its last show.
    drop_target: DropTarget<DropRegistration>,
    /// What the window said beside the pointer of the drag of another app at its last hover.
    outside_hint: RefCell<DropHint>,
    /// Whether the window moved its pointer over the tree for the drag of another app
    /// ([`Controller::leave_tree`]).
    moved_over_tree: Cell<bool>,
    /// The long press under way (module `pointer`).
    press: pointer::PressWork,
    /// The left button is down in the window, as winit told last: a drag of rows goes out of the
    /// window only while it is ([`Controller::drag_leaves`]), and no menu shows while it is
    /// ([`Controller::right_button_pressed`], [`Controller::held_key`]). Cleared, too, where
    /// nothing waits for its release any more: a drag of rows ended by Esc or a right press, or
    /// one that went out of the window.
    left_down: Cell<bool>,
    /// The drag of rows that left the window goes out on the next turn of the event loop
    /// ([`Controller::pointer_outside`]).
    leaving: Cell<bool>,
    /// How the drag of rows goes on out of the window ([`SystemDrag`]).
    system_drag: Cell<SystemDrag>,
    /// The theme, the density and the size of text chosen in the 보기 menu (THEME-07).
    look: Cell<Look>,
    /// Where the settings say the window was (LAY-07), until it is put there once, as the
    /// window system is about to make it ([`place_window`]).
    saved_place: Cell<Option<SavedPlace>>,
    /// The window's size, place and whether it is maximized, as the window system told them
    /// at its moves and resizes (module `persist`): what the settings keep of them.
    window_kept: RefCell<WindowKept>,
    /// What the settings keep of this window alone (LAY-07), as last seen
    /// ([`Controller::own_window`]): at first its part of the file, or what 새 창 gave it.
    own_part: RefCell<WindowSession>,
    /// The start asked for a maximized window: it is maximized once more as it shows
    /// ([`Controller::maximize_as_placed`]).
    maximize_after_show: Cell<bool>,
    /// The start opened this window, the one active last, with others: it takes the keyboard
    /// as it shows, after them ([`Controller::focus_as_started`]).
    focus_after_show: Cell<bool>,
    /// Stops a worker's look at copies and their originals once a newer look replaces it, and
    /// every look as the app ends.
    checks: RefCell<CopyChecks>,
    /// Puts the rows of long listings in a new order, the newest sort of each tab only.
    sorter: Sorter,
    dresser: Dresser,
    /// Matches the names of the pattern window's rows, the newest request only.
    matcher: Matcher,
    /// Makes the previews of the preview panel and quick look, the newest request only.
    previewer: Previewer,
    documents: document::Documents,
    /// The models of the preview's view.
    preview: PreviewModels,
    /// Runs until the next frame of the animation in quick look.
    frame_timer: slint::Timer,
    /// The light behind the panes ([`light`]).
    lamp: light::Lamp,
    /// The player of the sound or the video in the preview (VIEW-03).
    player: playing::PlayerPlace,
    /// The photo viewer (VIEW-04).
    photos: PhotoPlace,
    /// The text viewer (VIEW-06).
    text: TextPlace,
    /// The PDF viewer (VIEW-05).
    pdf: PdfPlace,
    /// The comparison of two folders (SYNC).
    compare: ComparePlace,
    /// The search for duplicate files (DUP).
    dups: DupsPlace,
    usage: UsagePlace,
    /// The keys of the services of AI and what is asked of them: one for all the windows.
    ai: Arc<crate::ai::desk::Desk>,
    ai_window: ai::AiWindow,
    /// The thumbnails of the icon views, and the icon size of Ctrl+wheel and a pinch.
    thumber: Thumber,
    /// The system's icons (THEME-08).
    icons: Iconer,
    /// What is in the files of the lists, for the columns that show it.
    facts: FactsReader,
    /// What the rules of the window that gives many names make of them (REN-02).
    batch: batch::BatchPlace,
    /// The workers of the properties window: what the listing does not tell and the count of
    /// what its folders hold, and the checksums of its files.
    measurer: Measurer,
    hasher: Hasher,
    /// The models of the properties window's view.
    properties: PropertiesModels,
    /// The worker of the system clipboard.
    clipper: Clipper,
    /// Asks the clipboard's change count while items the window cut are on it.
    clipboard_timer: slint::Timer,
    /// The titles of the menu of the apps that can open a file (macOS).
    open_with_apps: Rc<VecModel<SharedString>>,
    /// The app's folder for logs, until the state has it.
    log_dir: RefCell<Option<VPath>>,
    /// Shows the notifications of the system.
    notifier: OsNotifier,
    /// The tray icon while the window is hidden, and for as long as a resident app runs.
    tray: Rc<Tray>,
    /// The window hides once it has left the full screen of macOS ([`Controller::hide_in_tray`]).
    hiding: RefCell<Option<tray::Hiding>>,
    /// Stops the look for a second start's requests to show the window, as the app ends.
    request_stop: Rc<RefCell<Option<RequestStop>>>,
    /// The worker of the app's end, once [`Controller::quit`] started it.
    quitting: Rc<RefCell<Option<JoinHandle<()>>>>,
    /// Where the app runs from, for removing it; `None` until [`begin`] knows (and in the tests
    /// of the controller).
    removal: Rc<RefCell<Option<removal::Context>>>,
    /// How the window reaches files.
    files: Files,
    /// The thumbnails' disk cache folder, which a new window's thumbnails use too.
    cache_dir: Option<PathBuf>,
    /// The text of what the windows share of the settings as this window last told the others
    /// or was told by them ([`persist::shared_text`]): a change of it goes to the others.
    shared_sent: RefCell<Option<String>>,
}

/// What the windows share ([`windows`]): the job engine, the settings and their saves, the
/// notifications, the tray icon, the app's end and where the app runs from. Clones share them;
/// a new window takes a clone ([`Controller::shared`]).
#[derive(Clone)]
struct Shared {
    jobs: Jobs,
    settings: Rc<RefCell<Settings>>,
    saver: Saver,
    ledger: Rc<RefCell<SaveLedger>>,
    save_timer: Rc<slint::Timer>,
    save_failure_told: Rc<Cell<bool>>,
    collections: Rc<KeptCollections>,
    stickers: Rc<KeptStickers>,
    /// The disks that are being ejected.
    ejects: Ejects,
    /// What has the places of the sidebar found. Nothing looks for them in the tests of the controller.
    disks: Disks,
    /// What counts folders, one thing at a time for each disk, whichever window asks.
    desk: Desk,
    /// The keys of the services of AI and what is asked of them, for whichever window asks.
    ai: Arc<crate::ai::desk::Desk>,
    notifier: OsNotifier,
    tray: Rc<Tray>,
    request_stop: Rc<RefCell<Option<RequestStop>>>,
    quitting: Rc<RefCell<Option<JoinHandle<()>>>>,
    removal: Rc<RefCell<Option<removal::Context>>>,
    /// How the app reaches files.
    files: Files,
    /// The app's folder for logs: each window's state takes it as it opens.
    log_dir: Option<VPath>,
    /// The thumbnails' disk cache folder.
    cache_dir: Option<PathBuf>,
    /// The system's icons that came, and what asks for them: nothing in the tests of the controller.
    icons: Rc<IconShelf>,
    icon_source: Option<IconSource>,
    /// The size and place of the job panel's own window, of which the app has one.
    job_kept: Rc<RefCell<WindowKept>>,
    /// Those of the photo viewer's window: each viewer opens where the last one was.
    photo_kept: Rc<RefCell<WindowKept>>,
    /// Those of the text viewer's window.
    text_kept: Rc<RefCell<WindowKept>>,
    /// Those of the PDF viewer's window.
    pdf_kept: Rc<RefCell<WindowKept>>,
    /// Those of the window that compares two folders.
    compare_kept: Rc<RefCell<WindowKept>>,
    /// Those of the window that finds duplicate files.
    dups_kept: Rc<RefCell<WindowKept>>,
    /// Those of the window of 디스크 사용량.
    usage_kept: Rc<RefCell<WindowKept>>,
}

impl Shared {
    /// The windows' share of a start with the job engine `jobs`, which reaches files as `files`
    /// does, and `settings`, written back by `saver`.
    fn new(jobs: Jobs, files: Files, settings: Settings, saver: Saver) -> Shared {
        let desk = Desk::new(files.readable());
        sums::follow_swaps(&desk);
        Shared {
            jobs,
            job_kept: Rc::new(RefCell::new(WindowKept::job(&settings))),
            photo_kept: Rc::new(RefCell::new(WindowKept::photo(&settings))),
            text_kept: Rc::new(RefCell::new(WindowKept::text(&settings))),
            pdf_kept: Rc::new(RefCell::new(WindowKept::pdf(&settings))),
            compare_kept: Rc::new(RefCell::new(WindowKept::compare(&settings))),
            dups_kept: Rc::new(RefCell::new(WindowKept::dups(&settings))),
            usage_kept: Rc::new(RefCell::new(WindowKept::usage(&settings))),
            ledger: Rc::new(RefCell::new(SaveLedger::new(
                settings.to_text().unwrap_or_default(),
                saver.writable(),
            ))),
            settings: Rc::new(RefCell::new(settings)),
            collections: Rc::new(KeptCollections::new(
                Collections::default(),
                saver.writable(),
                &saver,
            )),
            stickers: Rc::new(KeptStickers::empty(
                saver.config_dir().to_owned(),
                saver.writable(),
            )),
            saver,
            save_timer: Rc::new(slint::Timer::default()),
            save_failure_told: Rc::new(Cell::new(false)),
            ejects: Ejects::default(),
            disks: Disks::default(),
            desk,
            ai: Arc::new(crate::ai::desk::Desk::apart()),
            notifier: OsNotifier::system(None),
            tray: Rc::new(Tray::new(Box::new(SlintTray::new(|command| {
                windows::with_active(|c| c.tray_chosen(command));
            })))),
            request_stop: Rc::new(RefCell::new(None)),
            quitting: Rc::new(RefCell::new(None)),
            removal: Rc::new(RefCell::new(None)),
            files,
            log_dir: None,
            cache_dir: None,
            icons: Rc::default(),
            icon_source: None,
        }
    }
}

impl fmt::Debug for Controller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Controller")
            .field("state", &self.state)
            .field("tickets", &self.tickets)
            .finish_non_exhaustive()
    }
}

/// A model without rows, which `show` has the window show from now on.
fn shown_model<T: Clone + 'static>(show: impl FnOnce(ModelRc<T>)) -> Rc<VecModel<T>> {
    let model = Rc::new(VecModel::default());
    show(ModelRc::from(Rc::clone(&model)));
    model
}

/// The models of the rows of the sidebar's two trees, which `window` shows from now on.
fn tree_models(window: &MainWindow) -> [Rc<TreeRows>; 2] {
    let rows = [Rc::new(TreeRows::default()), Rc::new(TreeRows::default())];
    window.set_tree(ModelRc::from(Rc::clone(&rows[LEFT])));
    window.set_right_tree(ModelRc::from(Rc::clone(&rows[RIGHT])));
    rows
}

/// What the job engine told before the state was there.
#[derive(Debug)]
enum Early {
    Event(JobEvent),
    Question(Question),
    /// The job panel of the window this new one opened beside ([`AppState::job_seed`]).
    Seed(Box<JobSeed>),
    /// Another window started a job ([`AppState::track_other`]).
    Started(Started),
    /// A window closed and left this one its jobs and their questions
    /// ([`beside::Inheritance`]).
    Inherit(Box<beside::Inheritance>),
    /// Another program asked the app to open a place in this window
    /// ([`Controller::open_request`]): it opens once the window shows its folders.
    Asked {
        request: OpenRequest,
        /// The window, which a start at sign-in left hidden, shows for it.
        showed: bool,
        /// It is one of several asked for at once ([`AppState::open_asked_among`]).
        among: bool,
    },
    /// So many places of one ask did not open ([`AppState::asked_too_many`]).
    LeftOut(usize),
    /// The items to select in the folder this window opened at ([`AppState::select_asked`]): a
    /// place another program asked the app to open in a new window, or the command line's.
    Select(Vec<PathBuf>),
}

impl Controller {
    /// The controller of `window`, the first of the app's windows, with the job engine `jobs`
    /// and `settings`, written back by `saver`. It is the active window of the list from now
    /// on; it joins it with [`windows::insert`].
    fn new(window: &MainWindow, jobs: Jobs, settings: Settings, saver: Saver) -> Controller {
        let (mut parts, active) = settings.window_list();
        let part = parts.swap_remove(active);
        let files = Files::new(&std::env::temp_dir());
        let shared = Shared::new(jobs, files, settings, saver);
        Controller::with_shared(window, windows::reserve(), &part, shared)
    }

    /// The controller of `window`, the window `id` of the list, which shares `shared` with the
    /// others; `part`, its own part of the settings, says where it is and what its panes show.
    fn with_shared(
        window: &MainWindow,
        id: WindowId,
        part: &WindowSession,
        shared: Shared,
    ) -> Controller {
        let panel = PanelPlace::new(Rc::clone(&shared.job_kept));
        window.take_models(&panel);
        set_first_drag_payloads(window);
        let icons = Iconer::new(shared.icons, shared.icon_source);
        let look = shared.settings.borrow().look();
        Controller {
            id,
            window: window.as_weak(),
            loader: Loader::new(shared.files.all()).minding(shared.desk.clone()),
            jobs: shared.jobs,
            state: RefCell::new(None),
            early: RefCell::new(Vec::new()),
            converts_media: Cell::new(false),
            tz: RefCell::new(TimeZone::UTC),
            panel,
            shown_modal: RefCell::new(None),
            name_serial: Cell::new(0),
            dialog_serial: Cell::new(0),
            visit_rows: shown_model(|rows| window.set_visit_entries(rows)),
            visit_places: RefCell::new(Vec::new()),
            pick: PickModels::default(),
            tickets: RefCell::new(HashMap::new()),
            rechecks: RefCell::new(HashMap::new()),
            dimmed: RefCell::default(),
            menu_row: RefCell::default(),
            places: RefCell::new(Vec::new()),
            tree_rows: tree_models(window),
            subfolder_rows: Rc::new(VecModel::default()),
            panes: icons.panes(),
            shown: RefCell::new([None, None]),
            look: Cell::new(look),
            saved_place: Cell::new(Some(part.saved_place())),
            window_kept: RefCell::new(WindowKept::new(part)),
            own_part: RefCell::new(part.clone()),
            maximize_after_show: Cell::new(false),
            focus_after_show: Cell::new(false),
            ledger: shared.ledger,
            settings: shared.settings,
            saver: shared.saver,
            save_timer: shared.save_timer,
            save_failure_told: shared.save_failure_told,
            collections: shared.collections,
            stickers: shared.stickers,
            ejects: shared.ejects,
            disks: shared.disks,
            rows_settle: slint::Timer::default(),
            usage: UsagePlace::new(id, &shared.files, &shared.desk, shared.usage_kept),
            counter: Counter::new(shared.desk),
            ai: shared.ai,
            ai_window: ai::AiWindow::new(id),
            shown_drag: Cell::new(0),
            shown_links: Cell::new(LinkFacts::default()),
            spring: spring_for(id),
            dropped_files: RefCell::new(Vec::new()),
            pointer: Cell::new(None),
            drop_target: drop_target_for(id),
            outside_hint: RefCell::new(DropHint::default()),
            moved_over_tree: Cell::new(false),
            press: pointer::PressWork::new(),
            left_down: Cell::new(false),
            leaving: Cell::new(false),
            system_drag: Cell::new(dnd::drag_out as SystemDrag),
            checks: RefCell::new(CopyChecks::default()),
            sorter: sorter_for(id),
            dresser: dresser_for(id),
            matcher: matcher_for(id),
            previewer: previewer(id, shared.files.readable()),
            documents: document::Documents::new(id, &shared.files),
            preview: PreviewModels::of(window),
            frame_timer: slint::Timer::default(),
            lamp: light::Lamp::new(),
            player: playing::PlayerPlace::new(),
            photos: PhotoPlace::new(id, shared.files.readable(), shared.photo_kept),
            text: TextPlace::new(id, shared.files.readable(), shared.text_kept),
            pdf: PdfPlace::new(id, shared.files.readable(), shared.pdf_kept),
            compare: ComparePlace::new(id, shared.files.readable(), shared.compare_kept),
            dups: DupsPlace::new(id, shared.files.readable(), shared.dups_kept),
            thumber: Thumber::new(shared.cache_dir.clone()),
            icons,
            facts: FactsReader::new(),
            batch: batch::BatchPlace::new(id),
            measurer: measurer(id, shared.files.readable()),
            hasher: hasher(id, shared.files.readable()),
            properties: PropertiesModels::default(),
            clipper: clipper_for(id),
            clipboard_timer: slint::Timer::default(),
            open_with_apps: shown_model(|apps| window.set_open_with_apps(apps)),
            log_dir: RefCell::new(shared.log_dir),
            notifier: shared.notifier,
            tray: shared.tray,
            hiding: RefCell::new(None),
            request_stop: shared.request_stop,
            quitting: shared.quitting,
            removal: shared.removal,
            files: shared.files,
            cache_dir: shared.cache_dir,
            shared_sent: RefCell::new(None),
        }
    }

    /// What this window shares with the others, for a new one ([`Shared`]).
    fn shared(&self) -> Shared {
        Shared {
            jobs: self.jobs.clone(),
            settings: Rc::clone(&self.settings),
            saver: self.saver.clone(),
            ledger: Rc::clone(&self.ledger),
            save_timer: Rc::clone(&self.save_timer),
            save_failure_told: Rc::clone(&self.save_failure_told),
            collections: Rc::clone(&self.collections),
            stickers: Rc::clone(&self.stickers),
            ejects: self.ejects.clone(),
            disks: self.disks.clone(),
            desk: self.counter.desk.clone(),
            ai: Arc::clone(&self.ai),
            notifier: self.notifier.clone(),
            tray: Rc::clone(&self.tray),
            request_stop: Rc::clone(&self.request_stop),
            quitting: Rc::clone(&self.quitting),
            removal: Rc::clone(&self.removal),
            files: self.files.clone(),
            log_dir: self.log_dir.borrow().clone().or_else(|| {
                self.state
                    .borrow()
                    .as_ref()
                    .and_then(|state| state.log_dir().cloned())
            }),
            cache_dir: self.cache_dir.clone(),
            icons: self.icons.shared().0,
            icon_source: self.icons.shared().1,
            job_kept: Rc::clone(&self.panel.kept),
            photo_kept: Rc::clone(&self.photos.kept),
            text_kept: Rc::clone(&self.text.kept),
            pdf_kept: Rc::clone(&self.pdf.kept),
            compare_kept: Rc::clone(&self.compare.kept),
            dups_kept: Rc::clone(&self.dups.kept),
            usage_kept: Rc::clone(&self.usage.kept),
        }
    }

    /// The window's place in the app's list of windows.
    pub fn id(&self) -> WindowId {
        self.id
    }

    /// What the app keeps in a file that cannot be read, and is not written back.
    fn unreadable(&self) -> Option<&'static str> {
        if !self.saver.writable() {
            Some(words::settings_unreadable())
        } else if !self.collections.writable() {
            Some(words::collections_unreadable())
        } else {
            None
        }
    }

    /// Shows the tabs of `session` in the panes (`left` and `right` for a pane without), with
    /// dates in `tz`, once they are known, and the tree of the places if they came first. The
    /// tabs of `waiting` show home until their folders are found.
    fn open(
        &self,
        left: VPath,
        right: VPath,
        session: Session,
        waiting: &[Waiting],
        home: Option<VPath>,
        tz: &TimeZone,
    ) {
        for pane in &self.panes {
            pane.set_time_zone(tz.clone());
        }
        *self.tz.borrow_mut() = tz.clone();
        let (mut state, mut effects) = AppState::restore(left, right, session, waiting, home);
        state.set_time_zone(tz.clone());
        state.share_ejects(self.ejects.clone());
        state.set_recent_targets(self.settings.borrow().recent());
        // The favorites the user keeps, the folders visited last and whether their group is
        // folded.
        effects.extend(state.restore_sidebar(&self.settings.borrow()));
        // The tabs show the views remembered for their folders, and ask for their listings in
        // their orders; those of collections, with the items.
        state.set_views(self.settings.borrow().views());
        state.start_collections(self.collections.all());
        self.start_stickers(&mut state);
        {
            let settings = self.settings.borrow();
            state.set_drag_default(settings.drag_default);
            state.set_move_undo_toast(settings.move_undo_toast);
            state.set_on_error(settings.on_error);
            state.set_transfer_settings(settings.transfers);
            state.set_rename_settings(settings.rename.clone());
            effects.extend(state.set_ai_settings(settings.ai.clone()));
            state.set_pick_start(settings.pick_start);
            state.set_open_in(settings.open_in);
            state.set_system_menu_first(settings.system_menu_first);
            state.set_show_thumbnails(settings.show_thumbnails);
            state.set_system_icons(settings.system_icons);
            state.set_long_press(settings.long_press);
            state.set_long_press_ms(settings.long_press_ms);
            state.set_checkbox_select(settings.checkbox_select);
            state.set_mark_split_names(settings.mark_split_names);
            state.set_filter_by(settings.filter_by);
            state.set_flat(settings.flat_view);
            state.set_archive_settings(settings.archives);
            state.set_photo_settings(settings.photos);
            state.set_text_settings(settings.text);
            state.set_pdf_settings(settings.pdf);
            effects.extend(state.set_media_settings(settings.media));
        }
        state.offer_system_menu(rf_platform::shell::SYSTEM_MENU);
        state.set_removal_offer(self.removal.borrow().as_ref().and_then(|c| c.offer));
        state.settle_views(&mut effects);
        // The folders came while the app ends, which another window asked for: nothing is told
        // over the closing note (the windows that showed theirs told of the settings before).
        let ending = self.quitting.borrow().is_some();
        if let Some(note) = self.unreadable().filter(|_| !ending) {
            effects.push(Effect::Notice(note.to_owned()));
        }
        let places = self.places.borrow().clone();
        if !places.is_empty() {
            effects.extend(state.set_places(&places));
        }
        effects.extend(state.follow_active());
        state.note_visits();
        state.set_history(self.jobs.history());
        state.set_lanes(self.jobs.lanes());
        if let Some(dir) = self.log_dir.borrow_mut().take() {
            state.set_log_dir(dir);
        }
        state.set_tray(self.tray.offered());
        state.set_resident(resident::is_on(&self.settings.borrow()));
        // The window closes for the end as its folders show, as the windows that showed theirs
        // did, before it takes the engine's news that came before its state: the end's guards
        // drop here what they drop there (a question, the journal's error, a job's toast).
        if ending {
            state.app_ends();
        }
        let mut asked = Vec::new();
        for early in self.early.take() {
            effects.extend(match early {
                Early::Event(event) => state.job_event(event),
                Early::Question(question) => state.question(question),
                Early::Seed(seed) => {
                    state.seed_jobs(*seed);
                    Vec::new()
                }
                Early::Started(started) => {
                    state.track_other(started);
                    Vec::new()
                }
                Early::Inherit(inheritance) => inheritance.hand_to(&mut state),
                Early::Asked {
                    request,
                    showed,
                    among,
                } => {
                    asked.push((request, showed, among));
                    Vec::new()
                }
                Early::LeftOut(left) => state.asked_too_many(MOST_PLACES, left),
                Early::Select(select) => state.select_asked(&select),
            });
        }
        // At a start at sign-in the window waits behind the tray icon, unless something waits
        // for the user already.
        if resident::start_hidden() {
            effects.extend(state.start_hidden());
        }
        *self.state.borrow_mut() = Some(state);
        self.join_others();
        self.apply(effects);
        self.fit_preview();
        // In the order they came, now that the window shows its folders.
        for (request, showed, among) in asked {
            if showed && let Some(state) = self.state.borrow_mut().as_mut() {
                state.show_for_asked();
            }
            self.open_request_as(request, among);
        }
    }

    /// An event of the job engine. Progress only redraws the job panel; an end, the journal's
    /// news and the like change the state and the whole window.
    fn job_event(&self, event: JobEvent) {
        if self.state.borrow().is_none() {
            self.early.borrow_mut().push(Early::Event(event));
            return;
        }
        let quiet = matches!(
            event,
            JobEvent::Progress { .. }
                | JobEvent::Planned { .. }
                | JobEvent::State { .. }
                | JobEvent::Queue { .. }
        );
        if quiet {
            self.compare_follows(&event);
            self.dups_follow(&event);
            self.light_follows(&event);
            let history = redraws_history(&event);
            let effects = match self.state.borrow_mut().as_mut() {
                Some(state) => state.job_event(event),
                None => return,
            };
            self.sums_rest();
            if effects.is_empty() {
                self.redraw_jobs(history);
            } else {
                self.apply(effects);
            }
            return;
        }
        // The engine notes a job's record before its end is announced, so the history is up
        // to date now. Whether the window is in front decides whether the end is notified.
        let history = self.jobs.history();
        let active = self.window_active();
        let ended = match &event {
            JobEvent::Finished { id, report } => Some((*id, Arc::clone(report))),
            _ => None,
        };
        self.update(|state| {
            state.set_history(history);
            state.set_window_active(active);
            state.job_event(event)
        });
        self.sums_rest();
        if let Some((id, report)) = ended {
            self.compare_ended(&report);
            self.dups_job_ended(&report);
            self.light_ended(id, &report);
            self.look_for_gone();
        }
    }

    /// A question of a job.
    fn question(&self, question: Question) {
        if self.state.borrow().is_none() {
            self.early.borrow_mut().push(Early::Question(question));
            return;
        }
        self.update(|state| state.question(question));
    }

    /// Ends the app on a worker thread: the settings are written a last time (waiting
    /// [`FINAL_SAVE_WAIT`] at most), then the engine shuts down and the questions are released
    /// ([`Jobs::close_down`]), and then the event loop ends. The window shows the closing note
    /// meanwhile, and so does every other window, which takes no more work either
    /// ([`AppState::app_ends`]). One end at a time: once one is under way, an end asked again,
    /// from any window, does nothing. A worker that cannot start leaves the settings and the
    /// shutdown to [`crate::run`], after the event loop. From the start, no second start's
    /// request to show the window is taken ([`stop_requests_at_quit`]).
    fn quit(&self) {
        if self.quitting.borrow().is_some() {
            return;
        }
        self.each_window(Controller::close_for_end);
        let end = self.end_parts();
        let taken = end.last.is_some();
        let started = std::thread::Builder::new()
            .name("rf-ui-quit".to_owned())
            .spawn(move || {
                end_work(end);
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            });
        if let Ok(worker) = started {
            *self.quitting.borrow_mut() = Some(worker);
            return;
        }
        if taken {
            self.reopen_settings();
        }
        let _ = slint::quit_event_loop();
    }

    /// What the work of an end takes along ([`end_work`]): the engine, the saver, the notifier,
    /// the last text of the settings with every window's part, from the window active last of
    /// those that show their folders ([`Controller::final_settings`]), and the emptying of the
    /// cancelled cut the clipboard may still hold, asked now of the clipboard's worker of each
    /// window that cancelled one. From now on no second start's request to show a window is
    /// taken (the windows are about to go, and that start then tries the lock again,
    /// `instance::take_or_ask`), and every window's looks at copies stop (the state takes no
    /// answer while the app ends): each window does its own part ([`Controller::end_own`]).
    fn end_parts(&self) -> End {
        if let Some(stop) = self.request_stop.borrow().as_ref() {
            stop.stop();
        }
        // A check or a download under way stops now, and so does what is asked of a service of AI;
        // the end's worker waits for them, so that curl does not outlive the app. The keys go from
        // the memory.
        let network = update::stop().and(self.ai.stop_all());
        let mut cleared = Vec::new();
        self.each_window(|c| cleared.extend(c.end_own()));
        let ready = beside::ready_window().filter(|id| *id != self.id);
        let last = match ready {
            Some(id) => with(id, Controller::final_settings).flatten(),
            None => self.final_settings(),
        };
        End {
            jobs: self.jobs.clone(),
            saver: self.saver.clone(),
            notifier: self.notifier.clone(),
            last,
            collections: self.collections.last(),
            stickers: self.stickers.end(),
            cleared,
            network,
            files: self.files.clone(),
        }
    }

    /// This window's own part of the app's end ([`Controller::end_parts`]): its checks of the
    /// folders it shows stop, and a cut it cancelled that may still be on the clipboard is
    /// emptied from it. Gives the clipboard worker's answer to wait for, when it empties one.
    fn end_own(&self) -> Option<Receiver<Result<bool, ClipboardFailure>>> {
        self.checks.borrow_mut().stop();
        let left = self
            .state
            .try_borrow()
            .ok()
            .and_then(|state| state.as_ref().and_then(AppState::cut_left_on_clipboard));
        left.and_then(|change| self.clipper.clear_now(change))
    }

    /// The app ends, whichever window asked: this window closes for the end too, and shows the
    /// closing note at once ([`AppState::app_ends`]). Its viewers go at once.
    fn close_for_end(&self) {
        self.close_viewers();
        let closed = self
            .state
            .try_borrow_mut()
            .ok()
            .and_then(|mut state| state.as_mut().map(AppState::app_ends));
        if closed == Some(true) {
            self.redraw();
        }
    }

    /// Calls `f` with every open window's controller, the one active last first; with this
    /// one alone when it is not in the list (the tests' benches).
    fn each_window(&self, mut f: impl FnMut(&Controller)) {
        if with(self.id, |_| ()).is_some() {
            windows::for_each(f);
        } else {
            f(self);
        }
    }

    /// The end of the app when the event loop ends under it ([`end_at_exit`]): the worker of
    /// the end under way, to wait for; else a worker that does the end of [`Controller::quit`]
    /// without its question. `None` when the end is done, or when no worker could start and
    /// the end was done here.
    fn end_for_exit(&self) -> Option<JoinHandle<()>> {
        let pending = self.quitting.borrow_mut().take();
        end_once(
            pending,
            self.jobs.is_closed(),
            || {
                let end = self.end_parts();
                move || end_work(end)
            },
            |work| {
                std::thread::Builder::new()
                    .name("rf-ui-exit".to_owned())
                    .spawn(work)
            },
        )
    }

    /// Makes `found` the places of the sidebar: the roots of the tree, now or once the panes'
    /// folders are known.
    fn set_places(&self, found: &[Place]) {
        self.keep_places(found);
        self.update(|state| state.set_places(found));
    }

    /// Keeps `found` as the places of the sidebar, for the state that is to come and for new windows.
    fn keep_places(&self, found: &[Place]) {
        self.sums_leave(&self.places.borrow(), found);
        found.clone_into(&mut self.places.borrow_mut());
        // The same places found again keep the trees, whose rows show the new spaces.
        for rows in &self.tree_rows {
            rows.invalidate();
        }
    }

    /// The free space of the drive at `path`, read again after a job: the sidebar's place
    /// shows it from now on.
    fn drive_space(&self, path: &VPath, space: rf_platform::DiskSpace) {
        for place in self.places.borrow_mut().iter_mut() {
            if place.kind == places::PlaceKind::Drive && place.path == *path {
                place.space = Some(space);
            }
        }
        for rows in &self.tree_rows {
            rows.invalidate();
        }
        self.update(|state| {
            state.drive_space(path, space);
            Vec::new()
        });
    }

    /// A key (`repeat`: the system repeats a held one); `true` when the window used it. While
    /// the left button is down in the window, Esc ends a drag of rows and no key opens a menu
    /// ([`Controller::held_key`]). While the list of subfolders under a `›` shows, its keys
    /// (`keys::list_key`) go to it; any other command closes it as it does its work.
    fn key(&self, text: &str, mods: Mods, repeat: bool) -> bool {
        if let Some(used) = self.held_key(text, mods) {
            return used;
        }
        let listing = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.subfolders().is_some());
        if listing && let Some(key) = keys::list_key(text, mods, Os::CURRENT) {
            let page = self
                .window
                .upgrade()
                .and_then(|window| usize::try_from(window.get_subfolders_page()).ok())
                .unwrap_or(1);
            self.update(|state| state.subfolders_key(key, page));
            return true;
        }
        // A Space while a name is being typed types into it.
        let now = Instant::now();
        let typing = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.typing(now));
        let Some(command) = keys::pane_command(text, mods, Os::CURRENT, typing) else {
            return false;
        };
        // A held key starts one terminal, not one for each repeat, and labels once; the repeats go
        // nowhere.
        if repeat && (command.launches() || command.turns_labels()) {
            return true;
        }
        // How the active pane's view lays its rows out.
        let paging = self
            .window
            .upgrade()
            .map_or(Paging::rows(1), |window| Paging {
                line: usize::try_from(window.get_line_items()).unwrap_or(1),
                page: usize::try_from(window.get_page_rows()).unwrap_or(1),
            });
        // Esc alone may cancel a cut too; the other keys to clear the selection do not.
        // Only while the table still makes Esc its key to clear the selection.
        let escape = keys::cancels_cut(text, mods) && command == Command::ClearSelection;
        let mut used = false;
        self.update(|state| {
            let effects = if escape {
                state.escape(paging, now, repeat)
            } else {
                state.key(command, mods, paging, now)
            };
            used = effects.is_some();
            effects.unwrap_or_default()
        });
        used
    }

    /// A key while tree `tree` has the keys; `true` when it is used there. While the left
    /// button is down, as from the panes ([`Controller::held_key`]). A key of the tree moves in
    /// it; one of the panes' rows is used, and does nothing; any other goes on to the window's
    /// keys (`false`), as from the panes.
    fn tree_key(&self, tree: usize, text: &str, mods: Mods) -> bool {
        if let Some(used) = self.held_key(text, mods) {
            return used;
        }
        if let Some(key) = keys::tree_key(text, mods, Os::CURRENT) {
            self.update(|state| {
                let mut effects = state.tree_has_keys(tree);
                if effects.is_empty() {
                    effects = state.tree_key(key);
                }
                effects
            });
            return true;
        }
        keys::command_for(text, mods, Os::CURRENT).is_some_and(|command| command.acts_on_rows())
    }

    /// A key while the size slider of the thumbnail view has the keys, which it has not used
    /// itself (its arrows, Home and End); `true` when it is used there: one of the panes' rows
    /// does nothing, as from the tree ([`Controller::tree_key`]), and any other goes on to the
    /// window's keys (`false`). The keys that leave the slider are the window's own
    /// (`MainWindow`).
    fn size_key(&self, text: &str, mods: Mods) -> bool {
        if let Some(used) = self.held_key(text, mods) {
            return used;
        }
        keys::command_for(text, mods, Os::CURRENT).is_some_and(|command| command.acts_on_rows())
    }

    /// A key while the job panel has the keys; `true` when it is used there, as with the tree
    /// ([`Controller::tree_key`]).
    fn panel_key(&self, text: &str, mods: Mods) -> bool {
        if let Some(used) = self.held_key(text, mods) {
            return used;
        }
        if let Some(key) = keys::panel_key(text, mods, Os::CURRENT) {
            self.update(|state| state.panel_key(key));
            return true;
        }
        keys::command_for(text, mods, Os::CURRENT).is_some_and(|command| command.acts_on_rows())
    }

    /// Where a favorite dragged by its row would go, dropped at `place` (the gap `i` of the list
    /// of favorites, -1 for its end): the favorite's place and its place after the move; `None`
    /// anywhere else, and where it would stay.
    fn reorder_target(
        &self,
        (from, folder): &(usize, String),
        place: DropPlace,
        i: i32,
    ) -> Option<(usize, usize)> {
        if place != DropPlace::Favorites {
            return None;
        }
        let state = self.state.borrow();
        let to = state
            .as_ref()?
            .favorite_reorder_to(*from, folder, index(i))?;
        Some((*from, to))
    }

    /// The left button went down on favorite `i`: a drag of it, should one follow, carries it.
    fn favorite_pressed(&self, i: i32) {
        let Some(i) = index(i) else {
            return;
        };
        let folder = self
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.favorite_folder_text(i));
        if let (Some(folder), Some(window)) = (folder, self.window.upgrade()) {
            window.set_favorite_drag_data(ui_bridge::favorite_payload(i, &folder));
        }
    }

    /// A click on row `i` of tree `tree`'s list: a folder of the tree shows in the pane the tree
    /// follows, the head of the group of recent folders or of the labels folds them or opens them, a
    /// recent folder shows in that pane (a notice says so when it is gone).
    fn tree_clicked(&self, tree: usize, i: i32) {
        let Some(i) = index(i) else {
            return;
        };
        match self.tree_rows[tree].slot_at(i) {
            RowSlot::Tree(row) => self.update(|state| state.open_tree_row(tree, row)),
            RowSlot::RecentHead => self.update(AppState::toggle_recent_fold),
            RowSlot::WornHead => self.update(AppState::toggle_worn_fold),
            RowSlot::Recent(n) => self.update(|state| state.open_recent(tree, n)),
        }
    }

    /// The menu of favorite `i` is about to show: what is chosen is for it ([`SideRow`]).
    fn favorite_menu_opens(&self, i: i32) {
        let state = self.state.borrow();
        let row = index(i).and_then(|i| state.as_ref()?.side_favorite(i));
        drop(state);
        self.menu_is_for(row);
    }

    /// The menu of row `i` of tree `tree`'s list, which is no favorite, is about to show.
    fn row_menu_opens(&self, tree: usize, i: i32) {
        self.menu_is_for(self.side_row_at(tree, i));
    }

    fn menu_is_for(&self, row: Option<SideRow>) {
        let state = self.state.borrow();
        let on = |row: &SideRow| state.as_ref()?.disk_of_row(row);
        *self.menu_row.borrow_mut() = row.map(|row| {
            let disk = on(&row);
            (row, disk)
        });
    }

    /// What row `i` of tree `tree`'s list is now; `None` for the head of a group.
    fn side_row_at(&self, tree: usize, i: i32) -> Option<SideRow> {
        let state = self.state.borrow();
        let state = state.as_ref()?;
        match self.tree_rows[tree].slot_at(index(i)?) {
            RowSlot::Tree(row) => state.side_row(tree, row),
            RowSlot::Recent(n) => state.side_recent(n),
            RowSlot::RecentHead | RowSlot::WornHead => None,
        }
    }

    /// An item of the menu that opened for a row of tree `tree`'s sidebar.
    fn side_row_chosen(&self, tree: usize, name: &str) {
        let chosen = self.menu_row.take();
        if let Some((row, disk)) = chosen {
            // Another disk may have come in the place of the one that the menu opened for.
            self.update(|state| match disk {
                Some(disk) if state.is_replaced(&disk) => Vec::new(),
                _ => state.side_row_command(tree, &row, name),
            });
        }
    }

    /// The button of row `i` of tree `tree`'s list, which ejects its drive.
    fn eject_pressed(&self, tree: usize, i: i32) {
        // Nor for a row that came under the pointer a moment ago.
        if self.rows_settle.running() {
            return;
        }
        if let Some(row) = self.side_row_at(tree, i) {
            self.update(|state| state.side_row_command(tree, &row, EJECT_COMMAND));
        }
    }

    /// A click on the chevron of row `i` of tree `tree`'s list: that tree alone opens or
    /// closes it.
    fn tree_toggled(&self, tree: usize, i: i32) {
        let Some(i) = index(i) else {
            return;
        };
        if let RowSlot::Tree(row) = self.tree_rows[tree].slot_at(i) {
            self.update(|state| state.toggle_tree_row(tree, row));
        }
    }

    /// A drag with the payload `data` hovers over `place` (pane `side`, row or tab `index`):
    /// what a drop there does with the keys held now and 보기 ▸ 설정, which the pointer shows, or
    /// `none`. What it does, or why it does nothing there, shows beside the pointer. Called at
    /// every move of the pointer (and as the keys change), it changes nothing else and redraws
    /// nothing.
    fn drop_check(&self, data: &DataTransfer, place: DropPlace, side: i32, i: i32) -> DragAction {
        // A favorite dragged by its row goes only to another place of the list.
        if let Some(dragged) = ui_bridge::favorite_dragged(data) {
            if let Some(window) = self.window.upgrade() {
                window.invoke_drop_hint("".into(), false);
            }
            self.spring.hover(None);
            return match self.reorder_target(&dragged, place, i) {
                Some(_) => DragAction::Move,
                None => DragAction::None,
            };
        }
        let Some(spot) = ui_bridge::spot_of(place, side, i) else {
            return DragAction::None;
        };
        let id = ui_bridge::drag_id(data);
        let hover = match self.state.borrow_mut().as_mut() {
            Some(state) => state.drop_hover(id, spot),
            None => Hover::Nothing,
        };
        let action = match &hover {
            Hover::Takes(offer) => ui_bridge::drop_action(offer.choice),
            // The folders join the favorites, or the items the collection, or the label goes to them, or
            // new files come beside them: a copy cursor, a plus, for an addition.
            Hover::Keeps { .. }
            | Hover::Collects { .. }
            | Hover::Gives { .. }
            | Hover::Converts => DragAction::Copy,
            Hover::Refused(_)
            | Hover::NoPaths
            | Hover::NoKeep(_)
            | Hover::NoConvert(_)
            | Hover::Nothing => DragAction::None,
        };
        if let Some(window) = self.window.upgrade() {
            self.show_hover(&window, spot, &hover, action != DragAction::None);
        }
        action
    }

    /// What the window shows of a drag over `spot`, of rows or of another app, the place making
    /// `hover` of it, which a drop there takes or not (`takes`): what a drop does, or why it does
    /// nothing there, beside the pointer (DND-03); and the time of a rest, which runs while the
    /// drag stays on a place that takes it (DND-08). The place's frame is Slint's own for a drag
    /// of rows; the caller shows it for a drag of another app.
    fn show_hover(&self, window: &MainWindow, spot: DropSpot, hover: &Hover, takes: bool) {
        let hint = hover_words(hover, &hover_folder(hover));
        window.invoke_drop_hint(hint.into(), !takes);
        let rest = match hover {
            Hover::Takes(offer) if takes => Some((spot, offer.folder.clone())),
            Hover::Collects { name } if takes => Some((spot, collection_path(name))),
            Hover::Gives { what, .. } if takes => Some((spot, wearing_path(what))),
            _ => None,
        };
        self.spring.hover(rest);
    }

    /// A drag of another app (or of this app's rows, through the system's drag: this window's, or
    /// another window's whose record of the drag in flight names it, [`Controller::flight_of`])
    /// carrying `items`, with the keys `mods` held and allowing `allowed`, is over the point `at`
    /// of the window: what a drop there would do, for the system's pointer, or `None`. The window
    /// shows it as it shows a drag of rows: what a drop does or why not beside the pointer, the
    /// frame of the place that takes it, the time of a rest there; and the list or the tree under
    /// it scrolls when it is held near their ends (DND-08: `outside-over`, a step at each of
    /// their timer's turns while the system tells the same point, which it does every few tens
    /// of milliseconds). `None` too, at once, while the state is borrowed (the system calls this
    /// from a loop of its own inside the app's code).
    pub fn outside_over(
        &self,
        at: WindowPoint,
        items: &DroppedItems,
        mods: DragMods,
        allowed: Effects,
    ) -> Option<DropEffect> {
        self.outside_hint.take();
        if self.state.try_borrow_mut().is_err() {
            return None;
        }
        let window = self.window.upgrade()?;
        let place = ui_bridge::drop_place(&window, at);
        if place.found && ui_bridge::in_sidebar(place.place) {
            self.moved_over_tree.set(true);
        } else {
            self.leave_tree(&window);
        }
        let spot = ui_bridge::spot_found(&place);
        let flight = self.flight_of(items);
        let hover = match self.state.try_borrow_mut().ok()?.as_mut() {
            Some(state) => {
                state.drag_in_flight(flight.as_deref());
                state.outside_hover(spot, items, mods, allowed)
            }
            None => Hover::Nothing,
        };
        let effect = hover.effect(allowed);
        let pointer = window.global::<DragPointer<'_>>();
        pointer.set_x(at.x);
        pointer.set_y(at.y);
        let shown = spot.filter(|_| effect.is_some());
        window.set_outside_drop(ui_bridge::drop_at(shown));
        window.set_outside_over(place);
        window.set_outside_here(true);
        if let Some(spot) = spot {
            self.show_hover(&window, spot, &hover, effect.is_some());
            *self.outside_hint.borrow_mut() = system_hint(&hover);
        } else {
            window.invoke_drop_hint("".into(), false);
            self.spring.stop();
        }
        effect
    }

    /// What the window said beside the pointer of the drag of another app at its last hover
    /// ([`Controller::outside_over`]), for the system to show under its own (`system_hint`);
    /// empty for nothing.
    pub fn outside_hint(&self) -> DropHint {
        self.outside_hint.borrow().clone()
    }

    /// The drag of another app was dropped at the point `at` of the window, with the right
    /// button (`right_button`) or not: what was done, for the system (`None` for nothing, and for
    /// the menu of 놓을 때 묻기, which shows where the drop was); see
    /// [`AppState::outside_drop`]. What it does is carried out on the next turn of the event
    /// loop, once the system has its answer: a menu or a question shown now would run inside the
    /// system's drop. `None`, and nothing done, while the state is borrowed; what showed of the
    /// drag goes either way (`Controller::outside_gone`).
    pub fn outside_drop(
        &self,
        at: WindowPoint,
        items: DroppedItems,
        mods: DragMods,
        allowed: Effects,
        right_button: bool,
    ) -> Option<DropEffect> {
        // The place under the drop, while nothing is borrowed: over the tree, finding it moves
        // the window's pointer.
        let found = self
            .window
            .upgrade()
            .filter(|_| self.state.try_borrow_mut().is_ok())
            .map(|window| {
                let place = ui_bridge::drop_place(&window, at);
                if place.found && ui_bridge::in_sidebar(place.place) {
                    self.moved_over_tree.set(true);
                }
                (window, place)
            });
        // The drag is over, whether the drop can be made or not.
        self.outside_gone();
        let (window, place) = found?;
        let pointer = window.global::<DragPointer<'_>>();
        pointer.set_x(at.x);
        pointer.set_y(at.y);
        self.drop_outside(
            ui_bridge::spot_found(&place).filter(|_| !self.rows_moved(place.place)),
            items,
            mods,
            allowed,
            right_button,
        )
    }

    /// The drag of another app left the window without a drop: nothing shows of it any more,
    /// and nothing it rested on opens.
    pub fn outside_leave(&self) {
        self.outside_gone();
        if let Ok(mut state) = self.state.try_borrow_mut()
            && let Some(state) = state.as_mut()
        {
            state.outside_leave();
        }
    }

    /// The drag of another app is over (it left the window or was dropped, the drop made or
    /// not): nothing of it shows any more (the badge, the frame, a tree row under the pointer,
    /// the words under the system's pointer), and nothing of it runs on (the lists that scroll
    /// under it, the time of a rest). It needs nothing of the state, so it is done even while
    /// the state is borrowed.
    fn outside_gone(&self) {
        if let Some(window) = self.window.upgrade() {
            self.leave_tree(&window);
        }
        self.drag_gone();
        self.outside_hint.take();
    }

    /// The pointer that the window moved over the tree to find the row under a drag of another
    /// app ([`ui_bridge::drop_place`]) leaves it, once the drag has moved on, left or dropped: no
    /// row of the tree stays shown as under the mouse, which the system's drag does not move.
    fn leave_tree(&self, window: &MainWindow) {
        if self.moved_over_tree.replace(false) {
            ui_bridge::leave_tree(window);
        }
    }

    /// The record of the drag of rows in flight ([`windows::flight`]), when the system's drag
    /// that carries `items` is that drag from another window of the app: the id it carries is
    /// the record's. It is the registry's record, shared, so nothing of the window the rows came
    /// from is called or borrowed: that window may be inside the system's loop of the drag
    /// (Windows).
    fn flight_of(&self, items: &DroppedItems) -> Option<Rc<Flight>> {
        windows::flight().filter(|flight| flight.window != self.id && items.ours == Some(flight.id))
    }

    /// The drop of another app's drag on `spot`, as [`Controller::outside_drop`] makes it.
    fn drop_outside(
        &self,
        spot: Option<DropSpot>,
        items: DroppedItems,
        mods: DragMods,
        allowed: Effects,
        right_button: bool,
    ) -> Option<DropEffect> {
        let id = self.id;
        let flight = self.flight_of(&items);
        let (done, effects) = {
            let mut state = self.state.try_borrow_mut().ok()?;
            let state = state.as_mut()?;
            state.drag_in_flight(flight.as_deref());
            state.outside_drop(spot, items, mods, allowed, right_button)
        };
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(id, |c| c.update(move |_| effects));
        });
        done
    }

    /// winit told that the file at `path` was dropped on the window (X11, and wherever winit's
    /// own drop target takes drops): the files of one drop come one after another, so the next
    /// turn of the event loop takes all of them at once ([`Controller::files_dropped`]).
    fn file_dropped(&self, path: PathBuf) {
        let id = self.id;
        let first = {
            let mut dropped = self.dropped_files.borrow_mut();
            dropped.push(path);
            dropped.len() == 1
        };
        if first {
            slint::Timer::single_shot(Duration::ZERO, move || {
                with(id, Controller::files_dropped);
            });
        }
    }

    /// The files winit told were dropped go into the folder the active pane shows, as the rule
    /// of a drop's action chooses without a key: winit tells neither where the pointer was nor
    /// the keys held, nor whether the app they came from allows a move, so only a copy is
    /// allowed. The menu of 놓을 때 묻기 (the setting 매번 묻기) shows where the pointer was last.
    /// Nothing while a dialog, quick look or a list or menu of the window shows over the panes
    /// (`drops-blocked`), as a drag of another app finds no place then.
    fn files_dropped(&self) {
        let paths = self.dropped_files.take();
        if self
            .window
            .upgrade()
            .is_some_and(|window| window.invoke_drops_blocked())
        {
            return;
        }
        let Some(active) = self.state.borrow().as_ref().map(AppState::active) else {
            return;
        };
        if let Some(window) = self.window.upgrade() {
            let at = self.pointer.get().unwrap_or_else(|| {
                let size = window
                    .window()
                    .size()
                    .to_logical(window.window().scale_factor());
                WindowPoint {
                    x: size.width / 2.0,
                    y: size.height / 2.0,
                }
            });
            let pointer = window.global::<DragPointer<'_>>();
            pointer.set_x(at.x);
            pointer.set_y(at.y);
        }
        let spot = DropSpot::Pane {
            side: active,
            row: None,
        };
        let items = DroppedItems {
            paths,
            ..DroppedItems::default()
        };
        self.drop_outside(Some(spot), items, DragMods::default(), Effects::COPY, false);
    }

    /// The drag with the payload `data` was dropped on `place`: the place's folder gets the
    /// transfer of its items, or the menu of 놓을 때 묻기 shows, as the state chooses; what the
    /// drop did (a copy, a move), or `none`.
    fn drop_items(&self, data: &DataTransfer, place: DropPlace, side: i32, i: i32) -> DragAction {
        self.spring.stop();
        // A favorite dragged by its row moves to the gap it was dropped in.
        if let Some(dragged) = ui_bridge::favorite_dragged(data) {
            let Some((from, to)) = self.reorder_target(&dragged, place, i) else {
                return DragAction::None;
            };
            self.update(|state| state.favorite_move(from, to));
            return DragAction::Move;
        }
        let Some(spot) = ui_bridge::spot_of(place, side, i).filter(|_| !self.rows_moved(place))
        else {
            return DragAction::None;
        };
        let id = ui_bridge::drag_id(data);
        let mut done = DragAction::None;
        self.update(|state| {
            let effects = state.drop_items(id, spot);
            done = dropped_action(&effects);
            effects
        });
        done
    }

    /// The drag has rested on `spot` for [`SPRING_DELAY`](crate::state::SPRING_DELAY): the
    /// place opens, as the state says (a folder, a tab, a folder of the tree). What is under the
    /// still pointer may be another place then, which the window asks about again.
    fn spring_due(&self, spot: DropSpot) {
        let id = self.id;
        self.update(|state| state.drag_rests(spot));
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(id, Controller::hover_again);
        });
    }

    /// The drag over the window is over: it ended, dropped or not (`drag-finished` of a drag of
    /// rows, the left button let go), or it left the window; or a drag of another app left it or
    /// was dropped. Nothing it rested on opens, nothing shows beside its pointer or around a
    /// place, and the lists stop scrolling under it.
    fn drag_gone(&self) {
        self.spring.stop();
        if let Some(window) = self.window.upgrade() {
            window.invoke_drag_gone();
        }
    }

    /// [`Controller::drag_gone`] when a drag is over the window (`DragPointer.over`): the left
    /// button was let go (and Slint has taken the release), or the pointer is past the window's
    /// edges, where nothing tells the window of it. Nor does Slint tell the end of a drag whose
    /// row is gone (a folder opened under it, a list scrolled it away).
    fn drag_maybe_gone(&self) {
        let over = self
            .window
            .upgrade()
            .is_some_and(|window| window.global::<DragPointer<'_>>().get_over());
        if over {
            self.drag_gone();
        }
    }

    /// The pointer left the window, as winit told: a drag over the window is gone from it
    /// ([`Controller::drag_maybe_gone`]). With the left button up, Slint hears it too
    /// (`PointerExited`): its adapter passes no `CursorLeft` on while it thinks a button is
    /// pressed, as after a drag of rows that went on as the system's drag, whose release it never
    /// heard, and a row would stay shown as under the pointer. The hook runs before the adapter,
    /// so this exit is the first: the adapter's own, when it passes one on, comes second and
    /// finds nothing under the pointer. With the button down, the pointer that left is a drag's,
    /// which goes on.
    fn pointer_left(&self) {
        if !self.left_down.get()
            && let Some(window) = self.window.upgrade()
        {
            window
                .window()
                .dispatch_event(slint::platform::WindowEvent::PointerExited);
        }
        self.drag_maybe_gone();
    }

    /// The right button went down in the window: `true` when the press is kept from Slint.
    ///
    /// While the left button is down in the window, no menu shows, the app's or the system's:
    /// the menu's loop would take the left button's release, which winit then never tells, and a
    /// drag under way would go on with no button held, to drop at the next click, or to go out
    /// of the window as the system's drag, which drops at once where no button is held. A drag
    /// of rows ends there with no drop, as File Explorer ends its own at a right press
    /// ([`Controller::cancel_drag_of_rows`]). Slint, which passes a right press on to the place
    /// under the pointer during a drag, never sees it. With the left button up, the system's own
    /// menu may show in the place of the app's ([`Controller::right_pressed`]).
    fn right_button_pressed(&self) -> bool {
        if self.left_down.get() {
            self.cancel_drag_of_rows();
            return true;
        }
        self.right_pressed()
    }

    /// A key while the left button is down in the window ([`keys::held_key`]): Esc ends a drag of
    /// rows under way, and nothing else (the selection stays); a key that opens a menu opens
    /// none, as a right press shows none then ([`Controller::right_button_pressed`]). `Some`,
    /// whether the key is used, when it is one of those; `None` leaves the key to do what it
    /// always does (Esc too, when no drag of rows is under way).
    fn held_key(&self, text: &str, mods: Mods) -> Option<bool> {
        if !self.left_down.get() {
            return None;
        }
        match keys::held_key(text, mods, Os::CURRENT)? {
            keys::HeldKey::CancelDrag => self.cancel_drag_of_rows().then_some(true),
            keys::HeldKey::NoMenu => Some(true),
        }
    }

    /// Ends the drag of rows under way (the left button is down in the window, and a row's drag
    /// area drags: `DragPointer.rows`) with no drop, as Esc or a right press does; `true` when
    /// there was one. Slint's drag ends as when it goes out of the window as the system's drag
    /// ([`Controller::end_drag_of_rows`]), and the left button counts as up from now on: the
    /// release of a menu that showed anyway may never come, and the next exit from the window
    /// starts no drag out ([`Controller::drag_leaves`]). Its release, when it comes, drops
    /// nothing. The drag the press readied stays the state's until the next press: it never went
    /// out, and no drag of Slint carries it any more.
    fn cancel_drag_of_rows(&self) -> bool {
        let Some(window) = self.window.upgrade() else {
            return false;
        };
        if !self.left_down.get() || !window.global::<DragPointer<'_>>().get_rows() {
            return false;
        }
        self.end_drag_of_rows(&window);
        self.left_down.set(false);
        true
    }

    /// Slint's drag of rows ends with no drop: the pointer leaves the window as far as Slint
    /// knows (a `PointerExited`, after which `drag-finished` comes with `none`, never a drop,
    /// which a release would make where the last move was taken), `DragPointer` forgets it, and
    /// what the drag started stops: the time of a rest and the lists that scroll under it
    /// ([`Controller::drag_gone`]). From then on the window may name a place under the system's
    /// drag (`ui_bridge::drop_spot`), which moves Slint's pointer, since no drag of Slint's is
    /// under way.
    fn end_drag_of_rows(&self, window: &MainWindow) {
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerExited);
        window.global::<DragPointer<'_>>().set_rows(false);
        self.drag_gone();
    }

    /// The left button was let go, and Slint has taken the release: a drag of rows is over (its
    /// row, gone, may tell no end), and so is any drag over the window.
    fn left_button_released(&self) {
        if let Some(window) = self.window.upgrade() {
            window.global::<DragPointer<'_>>().set_rows(false);
        }
        self.drag_maybe_gone();
    }

    /// The pointer is past the window's edges, where a drag holds it: a drag of rows goes on as
    /// the system's drag, on the next turn of the event loop (DND-05 보내기,
    /// [`Controller::drag_leaves`]), where the system takes one ([`dnd::DRAGS_OUT`]; elsewhere it
    /// stays Slint's, and a release out there drops nothing); and any drag over the window is
    /// gone from it.
    fn pointer_outside(&self) {
        let id = self.id;
        let rows = self
            .window
            .upgrade()
            .is_some_and(|window| window.global::<DragPointer<'_>>().get_rows());
        if dnd::DRAGS_OUT && rows && !self.leaving.replace(true) {
            slint::Timer::single_shot(Duration::ZERO, move || {
                with(id, Controller::drag_leaves);
            });
        }
        self.drag_maybe_gone();
    }

    /// The drag of rows under way left the window ([`Controller::pointer_outside`]), and goes on
    /// as the system's drag, which other apps take (DND-05 보내기), while the left button is
    /// still down and the state lets it go ([`AppState::drag_leaves_window`]; else it stays
    /// Slint's):
    ///
    /// 1. Slint's drag ends with no drop, and what it started stops
    ///    ([`Controller::end_drag_of_rows`]).
    /// 2. The system's drag begins, with no borrow of the state held, if the left button is
    ///    still down as the system has it (`rf_platform::dnd::drag_out` checks): on Windows it
    ///    runs inside the call, and the window's own drop target answers it as it passes over the
    ///    window (module `drops`), the drag of rows that came back. Its end comes to
    ///    [`AppState::drag_out_ended`], which does nothing with what the taker did: the app
    ///    deletes nothing.
    ///
    /// From just before the system's drag begins until the system tells its end, the app's other
    /// windows find what it carries in the record of the drag in flight ([`windows::take_off`],
    /// [`AppState::flight`]): a drop on one of them is that window's drop of these rows, whose job
    /// it submits and whose undo it offers (DND-01, DND-07). This window does nothing more at the
    /// end, whatever that window made of it.
    fn drag_leaves(&self) {
        let id = self.id;
        self.leaving.set(false);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if !window.global::<DragPointer<'_>>().get_rows() || !self.left_down.get() {
            return;
        }
        let leaves = self.state.borrow_mut().as_mut().and_then(|state| {
            let out = state.drag_leaves_window()?;
            Some((out, state.flight(id)))
        });
        let Some((out, flight)) = leaves else {
            self.update(AppState::drag_stays);
            return;
        };
        self.end_drag_of_rows(&window);
        let ours = out.ours;
        if let Some(flight) = flight {
            windows::take_off(flight);
        }
        let done: Box<dyn FnOnce(Option<DropEffect>)> = Box::new(move |taken| {
            // At once, even should this window close before the next turn of the event loop:
            // the system's drag that ends here is no drag of rows for the other windows any more.
            windows::landed(ours);
            // Out of the system's call (macOS: its callback) first.
            slint::Timer::single_shot(Duration::ZERO, move || {
                with(id, |c| c.update(|state| state.drag_out_ended(ours, taken)));
            });
        });
        let begun = (self.system_drag.get())(self.owner(), &out.paths, Effects::ALL, ours, done);
        // Nothing waits for the button's release any more: the system's drag has it (winit hears
        // no release of it), or it is up already (a loop of the system took its release), or
        // Slint's drag is over anyway.
        self.left_down.set(false);
        if let Err(error) = begun {
            log_drag_out_failed(&error);
            windows::landed(ours);
            self.update(|state| state.drag_out_ended(ours, None));
        }
    }

    /// The modifier keys changed: the state chooses a drop's action with them from now on.
    /// While a drag hovers over the window, the window asks again where the pointer is, on the
    /// next turn of the event loop, so that the pointer and what shows beside it follow the keys
    /// without a move of the mouse. Slint asks again at the press of a key itself, but winit may
    /// tell the keys held after that press.
    fn modifiers_changed(&self, mods: DragMods) {
        let id = self.id;
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.modifiers_changed(mods);
        }
        if self
            .window
            .upgrade()
            .is_some_and(|window| window.global::<DragPointer<'_>>().get_over())
        {
            slint::Timer::single_shot(Duration::ZERO, move || {
                with(id, Controller::hover_again);
            });
        }
    }

    /// The pointer of the drag that hovers over the window moves to where it is, so that the
    /// place under it answers again ([`Controller::drop_check`]): the keys changed, a list
    /// scrolled under it, a place opened under it.
    fn hover_again(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let pointer = window.global::<DragPointer<'_>>();
        if !pointer.get_over() {
            return;
        }
        let position = slint::LogicalPosition::new(pointer.get_x(), pointer.get_y());
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
    }

    /// A left press on tab `i` of pane `side`: the tab shows, and the payload of a drag of it is
    /// ready for the drag that may follow.
    fn press_tab(&self, side: usize, i: i32) {
        self.update_at(i, |state, i| state.select_tab(side, i));
        let id = self
            .state
            .borrow()
            .as_ref()
            .map(|state| state.panes()[side].active_tab().id());
        if let (Some(id), Some(window)) = (id, self.window.upgrade()) {
            window.set_tab_drag_data(ui_bridge::tab_payload(id));
        }
    }

    /// What a drag with the payload `data` would do at `slot` of pane `side`'s strip: nothing
    /// for a payload that is no tab's, or a tab that cannot go into that strip; leave the tab
    /// where it is; or move it there. Called at every move of the pointer, and at every step
    /// the strip scrolls under it; it changes nothing.
    fn tab_move_check(&self, data: &DataTransfer, side: usize, slot: i32) -> TabDrop {
        let Some(id) = ui_bridge::tab_id(data) else {
            return TabDrop::Refused;
        };
        let state = self.state.borrow();
        let Some(state) = state.as_ref().filter(|state| state.tab_may_enter(id, side)) else {
            return TabDrop::Refused;
        };
        match index(slot) {
            Some(slot) if state.tab_drop_offer(id, side, slot) => TabDrop::Moves,
            _ => TabDrop::Stays,
        }
    }

    /// The drag with the payload `data` was dropped at `slot` of pane `side`'s strip: the tab it
    /// carries moves there, when it may; whether it did.
    fn tab_move_dropped(&self, data: &DataTransfer, side: usize, slot: i32) -> bool {
        let (Some(id), Some(slot)) = (ui_bridge::tab_id(data), index(slot)) else {
            return false;
        };
        let mut moved = false;
        self.update(|state| {
            moved = state.tab_drop_offer(id, side, slot);
            state.drop_tab(id, side, slot)
        });
        moved
    }

    /// The list of subfolders under a `›` is to close (a press elsewhere, the keys leaving the
    /// panes); nothing to do when none shows.
    fn close_subfolders(&self) {
        let listing = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.subfolders().is_some());
        if listing {
            self.update(|state| {
                state.close_subfolders();
                Vec::new()
            });
        }
    }

    /// The window's size changed: the settings keep it, the list of subfolders, which stays
    /// where its `›` was, closes, and the preview panel fits the new width.
    fn window_resized(&self) {
        self.close_subfolders();
        self.fit_preview();
        self.note_window_size();
        self.plan_save();
    }

    /// Gives the preview panel its width for the window's width, and hides it while the window
    /// is too narrow for it ([`preview_width`]); the setting stays.
    fn fit_preview(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let shown = window.window();
        let width = shown.size().to_logical(shown.scale_factor()).width;
        // Not laid out yet.
        if width <= 0.0 {
            return;
        }
        let fitted = preview_width(width);
        if let Some(fitted) = fitted {
            window.set_preview_width(fitted);
        }
        let cramped = fitted.is_none();
        let changed = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.preview_cramped() != cramped);
        if changed {
            self.update(|state| state.set_preview_cramped(cramped));
        }
    }

    /// Tab in the path field of pane `side`, which holds `text`: the completed text, empty when
    /// there is nothing to complete with.
    fn complete_path(&self, side: usize, text: &str) -> String {
        let mut completed = String::new();
        self.update(|state| match state.complete_path(side, text) {
            Some((text, effects)) => {
                completed = text;
                effects
            }
            None => Vec::new(),
        });
        completed
    }

    /// Tab in the destination picker's path field, which holds `text` (PICK-03): the completed
    /// text; `text` itself while the names it waits for are on their way (the field gets the
    /// completion then, [`Effect::FillPickPath`]); empty when there is nothing to complete, and
    /// Tab moves on to the picker's next stop.
    fn pick_complete_path(&self, text: &str) -> String {
        let mut completed = String::new();
        let mut waits = false;
        self.update(|state| {
            if let Some((text, effects)) = state.pick_complete_path(text) {
                completed = text;
                return effects;
            }
            waits = state.pick_completion_waits(text);
            Vec::new()
        });
        if waits { text.to_owned() } else { completed }
    }

    /// A key the destination picker does not take itself, held with `mods` (PICK-04): the
    /// window's key for a new folder makes one there. `true` when it did something.
    fn pick_key(&self, text: &str, mods: Mods) -> bool {
        let Some(command) = keys::command_for(text, mods, Os::CURRENT) else {
            return false;
        };
        let mut taken = false;
        self.update(|state| match state.pick_key(&command) {
            Some(effects) => {
                taken = true;
                effects
            }
            None => Vec::new(),
        });
        taken
    }

    /// The visit history's menu is about to show `way` (`None`: both ways around the current
    /// folder, from its key): its lines, from the active pane's tab (NAV-04).
    fn show_visits(&self, way: Option<Way>) {
        let lines = self
            .state
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, |state| ui_bridge::visit_rows(state, way));
        let (rows, places): (Vec<VisitEntry>, Vec<_>) = lines
            .into_iter()
            .map(|(row, place)| {
                let shown = (row.way, row.index, place);
                (row, shown)
            })
            .unzip();
        *self.visit_places.borrow_mut() = places;
        ui_bridge::set_rows(&self.visit_rows, rows);
    }

    /// The lines of the menus of the apps and of the visit history, in the words of now: the same
    /// apps and folders, in the same places.
    fn retitle_menu_lines(&self) {
        let stickers = self.stickers.all();
        let lines: Vec<VisitEntry> = self
            .visit_places
            .borrow()
            .iter()
            .map(|(way, index, place)| VisitEntry {
                title: ui_bridge::visit_title(place, &stickers).into(),
                way: *way,
                index: *index,
            })
            .collect();
        ui_bridge::set_rows(&self.visit_rows, lines);
        let apps = self
            .state
            .borrow()
            .as_ref()
            .map_or_else(Vec::new, AppState::app_titles);
        if !apps.is_empty() {
            ui_bridge::set_rows(
                &self.open_with_apps,
                apps.into_iter().map(SharedString::from).collect(),
            );
        }
    }

    /// Line `index` of way `way` of the visit history's menu was chosen: the folder it named,
    /// which the state checks the history still has there.
    fn visit_chosen(&self, way: i32, index: i32) {
        let (Some(which), Some(at)) = (ui_bridge::way_of(way), self::index(index)) else {
            return;
        };
        let shown = self
            .visit_places
            .borrow()
            .iter()
            .find(|(each, place, _)| *each == way && *place == index)
            .map(|(_, _, path)| path.clone());
        if let Some(shown) = shown {
            self.update(|state| state.history_chosen(which, at, &shown));
        }
    }

    /// Entry `index` of the item menu's 링크 만들기 ▸ was chosen: links in the folder of the pane,
    /// or, with Shift held as it was chosen, in a folder the picker finds (OPS-08). The keys are
    /// read as the system has them now (`rf_platform::dnd::held_mods`): the menu of the system's
    /// own ran a loop of its own, in which the window heard no key change.
    fn make_links(&self, index: usize) {
        let live = dnd::held_mods().shift;
        self.update(|state| {
            let pick = menu_choice_shift(Os::CURRENT, live, state.shift_held());
            state.make_links(index, pick)
        });
    }

    /// The menu of the filter box chose `by`: the rows are filtered in that way, and the box
    /// takes the keys again, to go on typing.
    fn filter_by(&self, by: FilterBy) {
        self.update(|state| {
            state.set_filter_by(by);
            vec![Effect::FocusFilter]
        });
    }

    /// The toggles of 보기 ▸ 설정, 선택 and 보기 ▸ 작업 패널, and the ways of the filter box: true
    /// when `name` was one of them.
    fn toggle_command(&self, name: &str) -> bool {
        match name {
            "toggle-move-undo-toast" => {
                self.update(|state| {
                    state.set_move_undo_toast(!state.move_undo_toast());
                    Vec::new()
                });
            }
            "toggle-ask-on-error" => {
                self.update(|state| {
                    state.set_on_error(match state.on_error() {
                        OnError::Continue => OnError::Ask,
                        OnError::Ask => OnError::Continue,
                    });
                    Vec::new()
                });
            }
            "toggle-pick-start" => {
                self.update(|state| {
                    state.set_pick_start(match state.pick_start() {
                        PickStart::Opposite => PickStart::Last,
                        PickStart::Last => PickStart::Opposite,
                    });
                    Vec::new()
                });
            }
            "toggle-system-menu-first" => {
                self.update(|state| {
                    state.set_system_menu_first(!state.system_menu_first());
                    Vec::new()
                });
            }
            "toggle-long-press" => {
                self.update(|state| {
                    state.set_long_press(!state.long_press());
                    Vec::new()
                });
            }
            "toggle-checkboxes" => {
                self.update(|state| {
                    state.toggle_checkbox_mode();
                    Vec::new()
                });
            }
            "toggle-split-names" => {
                self.update(|state| {
                    state.set_mark_split_names(!state.mark_split_names());
                    Vec::new()
                });
            }
            "filter-wildcards" => self.filter_by(FilterBy::Wildcards),
            "filter-text" => self.filter_by(FilterBy::Text),
            "filter-regex" => self.filter_by(FilterBy::Regex),
            "toggle-thumbnails" => {
                self.update(|state| {
                    state.set_show_thumbnails(!state.show_thumbnails());
                    Vec::new()
                });
            }
            "toggle-system-icons" => {
                self.update(|state| {
                    state.set_system_icons(!state.system_icons());
                    Vec::new()
                });
            }
            "toggle-jobs-window" => {
                self.update(|state| {
                    state.set_jobs_window(!state.layout().jobs_window);
                    Vec::new()
                });
            }
            "toggle-toolbar" => self.update(AppState::toggle_toolbar),
            "open-as-archive" => self.update(AppState::open_as_archive),
            "open-in-app" => self.update(AppState::open_in_app),
            "tree-shared" => self.update(|state| state.set_tree_mode(TreeMode::Shared)),
            "tree-per-pane" => self.update(|state| state.set_tree_mode(TreeMode::PerPane)),
            "tree-hidden" => self.update(|state| state.set_tree_mode(TreeMode::Hidden)),
            _ => return self.archive_command(name),
        }
        true
    }

    /// A toolbar button or a menu item: the same command as its key. A row menu's 붙여넣기 and
    /// 여기로 이동 paste into the folder of its row, and 경로 복사 has a form for each item.
    fn command(&self, name: &str) {
        if self.toggle_command(name) || self.place_command(name) || self.convert_command(name) {
            return;
        }
        match name {
            "paste-into" => return self.update(|state| state.paste_from_menu(false)),
            "folder-properties" => return self.update(AppState::folder_properties),
            "folder-terminal" => return self.update(AppState::folder_terminal),
            "folder-dups" => return self.update(AppState::folder_dups),
            "open-system-files" => return self.update(AppState::open_in_system_files),
            "folder-system-files" => return self.update(AppState::folder_in_system_files),
            "more-options" => return self.update(|state| state.more_options(false)),
            "folder-more-options" => return self.update(|state| state.more_options(true)),
            "share" => return self.update(AppState::share),
            "add-favorite" => return self.update(AppState::favorite_add_selected),
            "compose-names" => return self.update(AppState::compose_asked),
            "paste-move-into" => return self.update(|state| state.paste_from_menu(true)),
            "remove-app" | "open-uninstaller" => return self.update(AppState::removal_asked),
            "new-file" => return self.update(AppState::new_file),
            _ => {}
        }
        if let Some(index) = name
            .strip_prefix("link-")
            .and_then(|number| number.parse().ok())
        {
            return self.make_links(index);
        }
        if let Some(form) = name
            .strip_prefix("copy-path-")
            .and_then(|number| number.parse().ok())
            .and_then(PathForm::from_number)
        {
            return self.update(|state| state.copy_paths_as(form));
        }
        let command = match name {
            "back" => Command::Back,
            "forward" => Command::Forward,
            "up" => Command::Up,
            "new-folder" => Command::NewFolder,
            "copy" => Command::CopyTo,
            "move" => Command::MoveTo,
            "unpack" => Command::Unpack,
            "pack" => Command::Pack,
            "delete" => Command::Trash,
            "delete-permanently" => Command::DeletePermanently,
            "rename" => Command::Rename,
            "open" => Command::Open,
            "undo" => Command::Undo,
            "redo" => Command::Redo,
            "toggle-hidden" => Command::ToggleHidden,
            "new-window" => Command::NewWindow,
            "close-window" => Command::CloseWindow,
            "quit" => Command::Quit,
            "toggle-extensions" => Command::ToggleExtensions,
            "select-all" => Command::SelectAll,
            "clear-selection" => Command::ClearSelection,
            "invert-selection" => Command::InvertSelection,
            "select-pattern" => Command::SelectPattern,
            "select-same-extension" => Command::SelectSameExtension,
            "refresh" => Command::Refresh,
            "toggle-tree" => Command::ToggleTree,
            "focus-tree" => Command::FocusTree,
            "toggle-preview" => Command::TogglePreview,
            "toggle-dual" => Command::ToggleDualPane,
            "toggle-split" => Command::ToggleSplit,
            "swap-panes" => Command::SwapPanes,
            "same-folder" => Command::SameFolderInOther,
            "toggle-sync" => Command::SyncNavigation,
            "compare-folders" => Command::CompareFolders,
            "find-dups" => Command::FindDups,
            "view-details" => Command::ViewDetails,
            "view-list" => Command::ViewList,
            "view-small-icons" => Command::ViewSmallIcons,
            "view-medium-icons" => Command::ViewMediumIcons,
            "view-large-icons" => Command::ViewLargeIcons,
            "view-extra-large-icons" => Command::ViewExtraLargeIcons,
            "view-thumbnails" => Command::ViewThumbnails,
            "view-tiles" => Command::ViewTiles,
            "fit-columns" => Command::FitColumns,
            "quick-look" => Command::QuickLook,
            "view" => Command::View,
            "cut" => Command::Cut,
            "copy-files" => Command::Copy,
            "paste" => Command::Paste,
            "paste-move" => Command::PasteMove,
            "properties" => Command::Properties,
            "open-with" => Command::OpenWith,
            "run-as-admin" => Command::RunAsAdmin,
            "open-terminal" => Command::OpenTerminal,
            "search" => Command::Search,
            "flat-view" => Command::FlatView,
            "open-location" => Command::OpenLocation,
            "system-properties" => Command::SystemProperties,
            _ => return,
        };
        self.update(|state| {
            state
                .key(command, Mods::default(), Paging::rows(1), Instant::now())
                .unwrap_or_default()
        });
    }

    /// The commands of the trash (its menus, its strip), of the drives, the settings of AI, about collections and of the filter by
    /// labels and tags: true when `name` was one of them.
    fn place_command(&self, name: &str) -> bool {
        if name.starts_with("filter-worn") {
            self.update(|state| state.filter_by_worn(name).unwrap_or_default());
        } else if TRASH_COMMANDS.contains(&name) {
            self.update(|state| state.trash_command(name).unwrap_or_default());
        } else if name == EJECT_COMMAND {
            self.update(AppState::eject_chosen);
        } else if name == USAGE_COMMAND {
            self.update(AppState::chosen_usage);
        } else if name == "ai-settings" {
            self.update(AppState::open_ai_settings);
        } else if name == "folder-usage" {
            self.update(AppState::folder_usage);
        } else if let Some(asked) = CollectionAsk::of(name) {
            self.update(|state| state.collection_menu(&asked));
        } else if let Some(asked) = StickerAsk::of(name) {
            self.update(|state| state.sticker_ask(state.active(), asked));
        } else {
            return false;
        }
        true
    }

    /// Carries out `effect` on the job engine, and follows the job it started, if any, in every
    /// window. Gives what is to be said when it may not start ([`Controller::held_by_eject`]).
    fn job_work(&self, effect: jobs::JobEffect) -> Option<Effect> {
        let held = self.held_by_eject(&effect);
        if held.is_some() {
            return held;
        }
        let started = self.jobs.carry_out(effect)?;
        self.tell_started(&started);
        self.compare_started(&started);
        self.dups_started(&started);
        self.light_started(&started, true);
        if started.work == words::JobWork::Open {
            Controller::show_job_later(started.id);
        }
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.track(started);
        }
        None
    }

    /// Changes the state with `f`, drops the address bar's lists that the change left behind,
    /// lets the tree follow the active pane, gives each tab that came to another folder the view
    /// remembered for that folder and hands the sorts too long for this thread to a worker
    /// ([`AppState::settle_views`]), then carries out what all of them return and redraws.
    fn update(&self, f: impl FnOnce(&mut AppState) -> Vec<Effect>) {
        let effects = {
            let mut state = self.state.borrow_mut();
            let Some(state) = state.as_mut() else {
                return;
            };
            let mut effects = f(state);
            state.drop_stale_address();
            effects.extend(state.follow_active());
            state.note_visits();
            self.ask_sums_of_new(state);
            state.settle_views(&mut effects);
            effects.extend(state.follow_preview());
            effects.extend(state.follow_properties());
            // Nothing that asks the user stays behind a hidden window.
            effects.extend(state.follow_background());
            let forgets = state.forget_passwords(&effects);
            effects.extend(forgets);
            effects.extend(state.check_folders_due(Instant::now()));
            effects
        };
        self.apply(effects);
        self.follow_batch();
    }

    /// [`Controller::update`] for a callback about position `i`; nothing for a negative one.
    fn update_at(&self, i: i32, f: impl FnOnce(&mut AppState, usize) -> Vec<Effect>) {
        if let Some(i) = index(i) {
            self.update(|state| f(state, i));
        }
    }

    fn loaded(&self, event: LoadEvent) {
        self.update(|state| state.loaded(event));
    }

    /// The windows about whole folders: the comparison of two, the search for duplicate files, and what
    /// takes the room.
    fn open_folder_window(&self, effect: Effect) {
        match effect {
            Effect::Compare(left, right) => self.show_compare(left, right),
            Effect::FindDups(folders) => self.show_dups(folders),
            Effect::ShowUsage(subject) => self.show_usage(subject),
            _ => {}
        }
    }

    /// Changes what the windows have in common: the collections, or the labels and tags.
    fn change_shared(&self, effect: Effect) {
        match effect {
            Effect::CollectionsChanged(renamed) => self.collections_changed(renamed.as_ref()),
            Effect::TurnStickers {
                again,
                order,
                stamp,
            } => self.turn_stickers(again, order, stamp),
            Effect::Stickers(work) => self.sticker_work(work),
            _ => {}
        }
    }

    fn apply(&self, effects: Vec<Effect>) {
        let mut on_screen = Vec::new();
        let mut job_asked = false;
        for effect in effects {
            match effect {
                Effect::Job(effect) => {
                    job_asked = true;
                    on_screen.extend(self.job_work(effect));
                }
                Effect::NewWindow | Effect::OpenWindow { .. } => self.open_window(effect),
                Effect::ShowPhotos(photos) => self.show_photos(photos),
                Effect::ShowText(_) | Effect::ShowPdf(_) => self.open_viewer(effect),
                Effect::Compare(..) | Effect::FindDups(_) | Effect::ShowUsage(_) => {
                    self.open_folder_window(effect);
                }
                Effect::Player(_) | Effect::Document(_) => self.preview_work(effect),
                Effect::CloseWindow | Effect::AskQuit | Effect::Quit => self.leave(&effect),
                Effect::CheckTrash { .. }
                | Effect::CheckCopies { .. }
                | Effect::CheckFolders(_)
                | Effect::KeepDropped { .. }
                | Effect::Collect(_)
                | Effect::LookToGive(_)
                | Effect::AskOriginals(_)
                | Effect::FindExisting { .. }
                | Effect::InspectTarget { .. }
                | Effect::FindPlaces
                | Effect::LookAtAsked { .. }
                | Effect::Recheck(_)
                | Effect::ReadSpace { .. } => self.on_worker(effect),
                Effect::CollectionsChanged(_)
                | Effect::Stickers(_)
                | Effect::TurnStickers { .. } => self.change_shared(effect),
                Effect::SaveLog { report, folder } => self.save_log(report, folder),
                Effect::Removal(_) | Effect::Update(_) | Effect::Ai(_) => self.app_work(effect),
                Effect::Notify(_)
                | Effect::ToTray
                | Effect::FromTray
                | Effect::Eject { .. }
                | Effect::CloseEjectNote(_) => self.desktop(effect),
                Effect::Sort(_)
                | Effect::Dress(_)
                | Effect::SortFound { .. }
                | Effect::MatchNames(_)
                | Effect::Preview(_)
                | Effect::StopPreview
                | Effect::Measure(_)
                | Effect::StopMeasure
                | Effect::Hash(_)
                | Effect::StopHashes => self.to_newest(effect),
                Effect::Clipboard(work) => on_screen.extend(self.to_clipper(work)),
                Effect::Load(_) | Effect::LoadChildren(_) | Effect::ListNames(_) => {
                    self.list(effect);
                }
                Effect::Follow { generation, link } => self.follow(generation, link),
                Effect::OpenFile(file) => open_file(self.id, file),
                Effect::Archive(work) => self.archive_work(work),
                Effect::Shell(work) => ask_system(self.id, work, self.owner()),
                Effect::ReloadLater {
                    generation,
                    path,
                    after,
                } => reload_later(self.id, generation, path, after),
                Effect::Notice(_)
                | Effect::EditPath(_)
                | Effect::FillPath { .. }
                | Effect::FillPickPath(_)
                | Effect::FocusFilter
                | Effect::ShowViewMenu
                | Effect::FocusTree(_)
                | Effect::FocusPanes
                | Effect::FocusPanel
                | Effect::ScrollTo { .. }
                | Effect::ScrollSideways { .. }
                | Effect::FitColumns(_)
                | Effect::ScrollTree { .. }
                | Effect::ScrollRecent { .. }
                | Effect::ScrollPickTree(_)
                | Effect::ShowMenu(_)
                | Effect::SystemMenu(_)
                | Effect::Share(_)
                | Effect::Toast { .. }
                | Effect::Busy { .. }
                | Effect::NotBusy(_) => on_screen.push(effect),
            }
        }
        if job_asked {
            // An undo or a redo took its record off the history; a new job will note one when
            // it ends.
            let history = self.jobs.history();
            if let Some(state) = self.state.borrow_mut().as_mut() {
                state.set_history(history);
            }
        }
        self.drop_stale_tickets();
        self.redraw();
        self.watch_clipboard();
        // After the redraw, so that the rows to scroll to are there.
        for effect in on_screen {
            self.show(effect);
        }
        // Any change may be one the settings keep (a tab, the hidden items, a recent target).
        self.plan_save();
    }

    /// Hands `work` to the thread of the clipboard; the notice when there is none.
    fn to_clipper(&self, work: ClipboardWork) -> Option<Effect> {
        let taken = self.clipper.submit(work);
        (!taken).then(|| Effect::Notice(words::background_failed().to_owned()))
    }

    /// Finds where `link` leads ([`Effect::Follow`]).
    fn follow(&self, generation: u64, link: VPath) {
        let id = self.id;
        self.loader.follow(generation, link, move |followed| {
            post(id, move |c| c.update(|state| state.followed(followed)));
        });
    }

    /// What plays or is drawn in the preview by something of its own: a player, or the program of a
    /// document.
    fn preview_work(&self, effect: Effect) {
        match effect {
            Effect::Player(ask) => self.player_work(ask),
            Effect::Document(order) => self.document_work(order),
            // [`Controller::apply`] gives it no other one.
            _ => {}
        }
    }

    /// Closes the window or ends the app, after the turn of the event loop that asks for it unless
    /// the app was asked before ([`Effect::Quit`]).
    fn leave(&self, effect: &Effect) {
        match effect {
            Effect::CloseWindow => self.close_later(),
            Effect::AskQuit => self.quit_later(),
            Effect::Quit => self.quit(),
            _ => {}
        }
    }

    /// Carries out a step of what the app does to itself, not to a window: its removal
    /// ([`Effect::Removal`]) or its update ([`Effect::Update`]).
    fn app_work(&self, effect: Effect) {
        match effect {
            Effect::Removal(work) => self.removal_work(work),
            Effect::Update(work) => self.update_work(work),
            Effect::Ai(task) => self.ai_task(task),
            _ => {}
        }
    }

    /// What a worker that asked the system something has for the window: the apps for the menu
    /// of 연결 프로그램, or a notice of what was not done.
    fn shell_news(&self, news: ShellNews) {
        match news {
            ShellNews::Apps { token, found } => {
                self.update(|state| state.apps_found(token, found));
            }
            ShellNews::Failed(action, kind) => {
                self.notice(&words::shell_failed(action, kind, Os::CURRENT));
            }
            ShellNews::LinkElsewhere { folder } => self.notice(words::link_elsewhere(folder)),
        }
    }

    /// What the clipboard's worker did, for the state.
    fn clipboard_done(&self, done: Done) {
        match done {
            Done::Put { token, result } => self.update(|state| state.clipboard_put(token, result)),
            Done::Read { token, result } => {
                self.update(|state| state.clipboard_read(token, result));
            }
            Done::Inside { token, items } => self.update(|state| state.inside_read(token, items)),
            Done::Paths(result) => self.update(|state| state.paths_copied(result)),
            Done::Text { token, result } => {
                self.update(|state| state.checksum_copied(token, result));
            }
            Done::Picked(PickedIn::Text, result) => self.text_copied(result.is_ok()),
            Done::Picked(PickedIn::Pdf, result) => self.pdf_copied(result.is_ok()),
            Done::Cleared { change, result } => {
                self.update(|state| state.clipboard_cleared(change, result));
            }
            // Most polls find the clipboard as it was: the window is drawn again only for one
            // that ends the dimming or tries again to empty it.
            Done::Polled(change) => {
                let effects = self
                    .state
                    .borrow_mut()
                    .as_mut()
                    .and_then(|state| state.clipboard_polled(change));
                if let Some(effects) = effects {
                    self.apply(effects);
                }
            }
        }
    }

    /// Asks the clipboard's change count every [`CLIPBOARD_POLL`] while the state watches it
    /// ([`AppState::clipboard_watched`]), and not otherwise.
    fn watch_clipboard(&self) {
        let id = self.id;
        let watched = self
            .state
            .borrow()
            .as_ref()
            .is_some_and(AppState::clipboard_watched);
        if watched == self.clipboard_timer.running() {
            return;
        }
        if watched {
            self.clipboard_timer
                .start(TimerMode::Repeated, CLIPBOARD_POLL, move || {
                    with(id, |c| c.clipper.poll());
                });
        } else {
            self.clipboard_timer.stop();
        }
    }

    /// Hands `request` to the worker of the previews ([`Previewer`]), in the place of the one
    /// before.
    fn preview_on_worker(&self, request: preview::PreviewRequest) {
        if self.previewer.preview(request).is_err() {
            self.notice(words::background_failed());
        }
    }

    /// Looks whether the copies of `asked` are still those of their originals.
    fn check_copies(&self, asked: Effect) {
        let Effect::CheckCopies { token, copies, at } = asked else {
            return;
        };
        let id = self.id;
        let loader = self.loader.clone();
        let cancel = self.checks.borrow_mut().start();
        spawn_worker(id, "rf-ui-originals", move || {
            let found: Vec<_> = copies
                .iter()
                .map(|(made, original)| loader.check_copy(made, at, original, &cancel))
                .collect();
            post(id, move |c| {
                c.update(|state| state.copies_checked(token, &found));
            });
        });
    }

    /// Carries out an effect whose work blocks, on a worker thread of its own: its result comes
    /// back to the state on the UI thread.
    fn on_worker(&self, effect: Effect) {
        let id = self.id;
        match effect {
            Effect::CheckTrash { paths } => check_trash(id, paths),
            asked @ Effect::CheckCopies { .. } => self.check_copies(asked),
            Effect::ReadSpace { tabs, drives } => self.read_space(tabs, drives),
            Effect::Recheck(asked) => self.look_again(asked),
            Effect::FindPlaces => self.disks.find(),
            asked @ Effect::LookAtAsked { .. } => self.look_at_asked(asked),
            Effect::CheckFolders(folders) => check_folders(folders, id),
            Effect::KeepDropped {
                generation,
                sources,
                index,
            } => keep_dropped(generation, sources, index, id),
            Effect::Collect(asked) => self.collect(asked),
            Effect::LookToGive(asked) => self.look_to_give(asked),
            Effect::AskOriginals(asked) => self.ask_originals(asked),
            Effect::FindExisting { generation, path } => self.find_existing(generation, path),
            Effect::InspectTarget {
                generation,
                path,
                from_dir,
            } => {
                let loader = self.loader.clone();
                spawn_worker(id, "rf-ui-pick", move || {
                    let (path, facts) = loader.inspect_typed(path, &from_dir);
                    post(id, move |c| {
                        c.update(|state| state.target_inspected(generation, &path, facts));
                    });
                });
            }
            // `apply` carries these out itself: it hands only the ones above to this method.
            Effect::Load(_)
            | Effect::Sort(_)
            | Effect::Dress(_)
            | Effect::SortFound { .. }
            | Effect::MatchNames(_)
            | Effect::Preview(_)
            | Effect::StopPreview
            | Effect::Document(_)
            | Effect::Measure(_)
            | Effect::StopMeasure
            | Effect::Hash(_)
            | Effect::StopHashes
            | Effect::Clipboard(_)
            | Effect::LoadChildren(_)
            | Effect::ListNames(_)
            | Effect::Follow { .. }
            | Effect::OpenFile(_)
            | Effect::Archive(_)
            | Effect::Shell(_)
            | Effect::ShowMenu(_)
            | Effect::SystemMenu(_)
            | Effect::Share(_)
            | Effect::ReloadLater { .. }
            | Effect::Notice(_)
            | Effect::EditPath(_)
            | Effect::FillPath { .. }
            | Effect::FillPickPath(_)
            | Effect::FocusFilter
            | Effect::ShowViewMenu
            | Effect::FocusTree(_)
            | Effect::FocusPanes
            | Effect::FocusPanel
            | Effect::ScrollTo { .. }
            | Effect::ScrollSideways { .. }
            | Effect::FitColumns(_)
            | Effect::ScrollTree { .. }
            | Effect::ScrollRecent { .. }
            | Effect::ScrollPickTree(_)
            | Effect::Job(_)
            | Effect::Toast { .. }
            | Effect::Busy { .. }
            | Effect::NotBusy(_)
            | Effect::SaveLog { .. }
            | Effect::Quit
            | Effect::Removal(_)
            | Effect::Update(_)
            | Effect::Ai(_)
            | Effect::Notify(_)
            | Effect::ToTray
            | Effect::Eject { .. }
            | Effect::CloseEjectNote(_)
            | Effect::FromTray
            | Effect::CollectionsChanged(_)
            | Effect::Stickers(_)
            | Effect::TurnStickers { .. }
            | Effect::NewWindow
            | Effect::OpenWindow { .. }
            | Effect::CloseWindow
            | Effect::ShowPhotos(_)
            | Effect::ShowText(_)
            | Effect::ShowPdf(_)
            | Effect::Compare(..)
            | Effect::FindDups(_)
            | Effect::ShowUsage(_)
            | Effect::Player(_)
            | Effect::AskQuit => {}
        }
    }

    /// Finds the folder nearest to `path`, which the tab of `generation` showed and which has
    /// gone, once a folder replaced in one go has had time to come back.
    fn find_existing(&self, generation: u64, path: VPath) {
        let id = self.id;
        let loader = self.loader.clone();
        spawn_worker(id, "rf-ui-vanished", move || {
            std::thread::sleep(VANISHED_SETTLE);
            let found = loader.nearest_existing_parent(&path);
            post(id, move |c| {
                c.update(|state| state.found_existing(generation, &path, found, Instant::now()));
            });
        });
    }

    /// Looks again at the rows `asked` names of a list of what is below a folder, on a worker
    /// ([`Loader::recheck`]): the answer ([`LoadEvent::Rechecked`]) lets the tab's next look go.
    /// A look that was stopped does not answer: its tab has another generation by then, or the
    /// window rests.
    fn look_again(&self, mut asked: Recheck) {
        let id = self.id;
        asked.stickers = Snapshot(self.stickers.all());
        let loader = self.loader.clone();
        let generation = asked.generation;
        let cancel = self
            .rechecks
            .borrow_mut()
            .entry(generation)
            .or_default()
            .clone();
        spawn_worker(id, "rf-ui-recheck", move || {
            // A look that panics still answers, or the tab would never look again.
            let look = std::panic::AssertUnwindSafe(|| loader.recheck(&asked, &cancel));
            let changes = std::panic::catch_unwind(look).unwrap_or_default();
            if !cancel.is_cancelled() {
                post(id, move |c| {
                    c.loaded(LoadEvent::Rechecked {
                        generation,
                        changes,
                    });
                });
            }
        });
    }

    /// Gives the keys to the part of the window `effect` names: the filter box, the tree, the
    /// panes or the job panel (in its own window, when it shows there).
    fn give_keys(&self, effect: &Effect) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match effect {
            Effect::FocusFilter => window.invoke_focus_filter(),
            Effect::FocusTree(tree) => window.invoke_focus_tree(tree_number(*tree)),
            // The panel is under the panes, or in its own window, which comes to the front.
            Effect::FocusPanel => match self.shown_job_window() {
                Some(own) => {
                    // The keys are the panel's window's now, not the system's to give back.
                    self.panel.hand_back.set(None);
                    own.invoke_take_keys();
                    own.window()
                        .with_winit_window(slint::winit_030::winit::window::Window::focus_window);
                }
                None => window.invoke_focus_panel(),
            },
            _ => {
                window.invoke_focus_panes();
                // From the panel's own window (Esc, Tab, F6 there): the main window comes to
                // the front with the keys.
                if self.job_window_active() {
                    window
                        .window()
                        .with_winit_window(slint::winit_030::winit::window::Window::focus_window);
                }
            }
        }
    }

    /// Puts `text` into the path field of pane `side` while it is edited, or (`None`) into the
    /// destination picker's: a Tab that waited for the names that complete it has completed it.
    fn fill_path(&self, side: Option<usize>, text: String) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match side {
            Some(side) => window.invoke_fill_path(side_number(side), text.into()),
            None => window.invoke_fill_pick_path(text.into()),
        }
    }

    /// Does `act` with the window, while there is one.
    fn in_window(&self, act: impl FnOnce(&MainWindow)) {
        if let Some(window) = self.window.upgrade() {
            act(&window);
        }
    }

    /// Does an effect that shows on the screen.
    fn show(&self, effect: Effect) {
        match effect {
            Effect::Notice(text) => self.notice(&text),
            Effect::EditPath(side) => {
                self.in_window(|window| window.invoke_edit_path(side_number(side)));
            }
            Effect::FillPath { side, text } => self.fill_path(Some(side), text),
            Effect::FillPickPath(text) => self.fill_path(None, text),
            Effect::FocusFilter
            | Effect::FocusTree(_)
            | Effect::FocusPanes
            | Effect::FocusPanel => self.give_keys(&effect),
            Effect::ShowViewMenu => self.in_window(MainWindow::invoke_show_view_menu),
            Effect::ScrollTo { side, row } => self.scroll_to(side, row),
            Effect::ScrollSideways { side, right } => {
                self.in_window(|window| window.invoke_scroll_sideways(side_number(side), right));
            }
            Effect::FitColumns(side) => {
                self.in_window(|window| window.invoke_fit_columns(side_number(side)));
            }
            Effect::ScrollTree { .. } | Effect::ScrollRecent { .. } => self.scroll_sidebar(&effect),
            Effect::ScrollPickTree(row) => {
                let row = i32::try_from(row).unwrap_or(i32::MAX);
                self.in_window(|window| window.invoke_pick_tree_scroll_to(row));
            }
            Effect::Toast {
                token,
                text,
                action,
                time,
            } => self.show_toast(token, text, action, time),
            Effect::Busy { token, text } => {
                if let Some(window) = self.window.upgrade() {
                    window.invoke_show_busy(text.into(), i32::try_from(token).unwrap_or(0));
                }
            }
            Effect::NotBusy(token) => self.in_window(|window| {
                window.invoke_end_busy(i32::try_from(token).unwrap_or(0));
            }),
            Effect::ShowMenu(menu) => self.show_menu(menu),
            Effect::SystemMenu(ask) => self.ask_system_menu(ask),
            Effect::Share(paths) => self.ask_share(paths),
            // Carried out by `apply`.
            Effect::Load(_)
            | Effect::Sort(_)
            | Effect::Dress(_)
            | Effect::SortFound { .. }
            | Effect::Recheck(_)
            | Effect::MatchNames(_)
            | Effect::Preview(_)
            | Effect::StopPreview
            | Effect::Document(_)
            | Effect::Measure(_)
            | Effect::StopMeasure
            | Effect::Hash(_)
            | Effect::StopHashes
            | Effect::Clipboard(_)
            | Effect::LoadChildren(_)
            | Effect::ListNames(_)
            | Effect::FindExisting { .. }
            | Effect::Follow { .. }
            | Effect::ReloadLater { .. }
            | Effect::OpenFile(_)
            | Effect::Archive(_)
            | Effect::Shell(_)
            | Effect::Job(_)
            | Effect::CheckTrash { .. }
            | Effect::CheckCopies { .. }
            | Effect::CheckFolders(_)
            | Effect::KeepDropped { .. }
            | Effect::Collect(_)
            | Effect::LookToGive(_)
            | Effect::AskOriginals(_)
            | Effect::CollectionsChanged(_)
            | Effect::Stickers(_)
            | Effect::TurnStickers { .. }
            | Effect::InspectTarget { .. }
            | Effect::ReadSpace { .. }
            | Effect::SaveLog { .. }
            | Effect::Quit
            | Effect::Removal(_)
            | Effect::Update(_)
            | Effect::Ai(_)
            | Effect::Notify(_)
            | Effect::ToTray
            | Effect::Eject { .. }
            | Effect::CloseEjectNote(_)
            | Effect::FindPlaces
            | Effect::FromTray
            | Effect::NewWindow
            | Effect::OpenWindow { .. }
            | Effect::LookAtAsked { .. }
            | Effect::CloseWindow
            | Effect::ShowPhotos(_)
            | Effect::ShowText(_)
            | Effect::ShowPdf(_)
            | Effect::Compare(..)
            | Effect::FindDups(_)
            | Effect::ShowUsage(_)
            | Effect::Player(_)
            | Effect::AskQuit => {}
        }
    }

    /// Shows the toast `text` with the button `action` for the token `token`, for `time` or the
    /// toasts' own time ([`Effect::Toast`]).
    fn show_toast(&self, token: u64, text: String, action: String, time: Option<Duration>) {
        if let Some(window) = self.window.upgrade() {
            // A token past the range of a Slint int has no button to click.
            let token = i32::try_from(token).unwrap_or(0);
            match time {
                Some(time) => {
                    let ms = i64::try_from(time.as_millis()).unwrap_or(i64::MAX);
                    window.invoke_show_toast_for(text.into(), action.into(), token, ms);
                }
                None => window.invoke_show_toast(text.into(), action.into(), token),
            }
        }
    }

    /// Shows a menu that no click opened: the item menu or the folder's from the keys, the
    /// menu of the apps that can open a file, or the menu of 놓을 때 묻기 where a drop was.
    fn show_menu(&self, menu: MenuShown) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        match menu {
            MenuShown::Item { side, row } => window
                .invoke_show_item_menu(side_number(side), i32::try_from(row).unwrap_or(i32::MAX)),
            MenuShown::Folder(side) => window.invoke_show_blank_menu(side_number(side)),
            // The apps come from a worker, a while after 연결 프로그램으로 열기… closed the item
            // menu (and only for the request that is current, `AppState::apps_found`): another
            // menu that shows by then (the next one opened, a drop's that waits) stays, and the
            // apps' never shows.
            MenuShown::Apps(_) if window.get_app_menu_shows() => {}
            MenuShown::Apps(titles) => {
                ui_bridge::set_rows(
                    &self.open_with_apps,
                    titles.iter().map(SharedString::from).collect(),
                );
                window.invoke_show_open_with();
            }
            MenuShown::AskDrop {
                moves,
                copies,
                links,
                packs,
            } => window.invoke_show_drop_menu(moves, copies, links, packs),
            MenuShown::Convert => window.invoke_show_convert_menu(),
            MenuShown::Favorite { index } => {
                let (tree, row) = self.state.borrow().as_ref().map_or((LEFT, None), |state| {
                    (state.tree_with_keys(), state.tree_cursor_row())
                });
                let row = row.map_or(0, |row| self.tree_rows[tree].display_of(row));
                window.invoke_show_favorite_menu(tree_number(tree), number(index), number(row));
            }
            MenuShown::Collection { row } | MenuShown::Worn { row } | MenuShown::Trash { row } => {
                let state = self.state.borrow();
                let tree = state.as_ref().map_or(LEFT, AppState::tree_with_keys);
                drop(state);
                let row = self.tree_rows[tree].display_of(row);
                window.invoke_show_folder_menu(tree_number(tree), number(row));
            }
            MenuShown::FavoritesBlank => {
                let tree = self
                    .state
                    .borrow()
                    .as_ref()
                    .map_or(LEFT, AppState::tree_with_keys);
                window.invoke_show_favorites_blank_menu(tree_number(tree));
            }
            // Both ways around the current folder; the window asks for the lines.
            MenuShown::History => window.invoke_show_visits_menu(-1),
        }
    }

    /// Stops the loads of requests no tab waits for any more.
    fn drop_stale_tickets(&self) {
        let live = match self.state.borrow().as_ref() {
            Some(state) => state.generations(),
            None => return,
        };
        let stale: Vec<LoadTicket> = {
            let mut tickets = self.tickets.borrow_mut();
            let gone: Vec<u64> = tickets
                .keys()
                .filter(|generation| !live.contains(generation))
                .copied()
                .collect();
            gone.iter()
                .filter_map(|generation| tickets.remove(generation))
                .collect()
        };
        // Dropped outside the borrow: a drop waits for a sink call in progress.
        drop(stale);
        self.rechecks.borrow_mut().retain(|generation, cancel| {
            let wanted = live.contains(generation);
            if !wanted {
                cancel.cancel();
            }
            wanted
        });
    }

    fn notice(&self, text: &str) {
        if let Some(window) = self.window.upgrade() {
            window.invoke_show_notice(text.into());
        }
    }

    /// Scrolls the sidebar of a tree so that the row `scroll` names shows: a row of the tree
    /// ([`Effect::ScrollTree`]), or the keyboard cursor in its group of recent folders
    /// ([`Effect::ScrollRecent`]), at their places in its list.
    fn scroll_sidebar(&self, scroll: &Effect) {
        let (tree, display) = match *scroll {
            Effect::ScrollTree { tree, row } => (tree, self.tree_rows[tree].display_of(row)),
            Effect::ScrollRecent { tree, at } => (tree, self.tree_rows[tree].recent_display(at)),
            _ => return,
        };
        if let Some(window) = self.window.upgrade() {
            window.invoke_tree_scroll_to(tree_number(tree), number(display));
        }
    }

    fn scroll_to(&self, side: usize, row: usize) {
        if let Some(window) = self.window.upgrade() {
            window.invoke_scroll_to(side_number(side), i32::try_from(row).unwrap_or(i32::MAX));
        }
    }

    /// Dims the rows of pane `side` whose items are cut. Their names are worked out once for a
    /// cut and a folder: there can be as many as there are rows, and a walk of folders draws
    /// the pane again several times a second.
    fn show_cut(&self, state: &AppState, side: usize) {
        let tab = state.panes()[side].active_tab();
        let cut = state
            .cut_token()
            .map(|token| (token, tab.location().clone(), tab.deep().is_some()));
        let mut dimmed = self.dimmed.borrow_mut();
        if dimmed[side] != cut {
            self.panes[side].set_cut(state.cut_names(tab));
            dimmed[side] = cut;
        }
    }

    /// The window shows its folders from now on, and follows what the windows have in common: the jobs that
    /// run already, and the count of the folders.
    fn join_others(&self) {
        self.light_joins();
        self.sums_join();
    }

    /// What the rows on screen still wait for is read once they have been drawn.
    fn schedule_reads(&self) {
        self.schedule_thumbs();
        self.schedule_facts();
        self.schedule_icons();
        self.schedule_sums();
    }

    /// Shows the state: both panes, the toolbar's buttons for the active one, and the tree.
    fn redraw(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut scrolls = Vec::new();
        {
            let state = self.state.borrow();
            let Some(state) = state.as_ref() else {
                return;
            };
            self.follow_icons(state);
            let mut shown = self.shown.borrow_mut();
            for side in [LEFT, RIGHT] {
                let pane = &state.panes()[side];
                self.ready_rows(state, side);
                let mut view = self.panes[side].view_with(
                    pane,
                    side == state.active(),
                    state.drive_free_of(pane.active_tab().location()),
                );
                // A list of what is below the folder has a view that goes with it.
                view.own_view = pane.active_tab().deep().is_none()
                    && state.views().own(pane.active_tab().location()).is_some();
                view.trash.restores &= !state.clears_trash();
                let chevron = state
                    .subfolders()
                    .filter(|list| list.side() == side)
                    .map(Subfolders::index);
                self.panes[side].show_address(&mut view, state.completion(side), chevron);
                if side == LEFT {
                    window.set_left_pane(view);
                } else {
                    window.set_right_pane(view);
                }
                let tab = pane.active_tab();
                let now_shown = Some((pane.active(), tab.place()));
                if shown[side] != now_shown {
                    shown[side] = now_shown;
                    scrolls.push((side, tab.selection().cursor().unwrap_or(0)));
                }
            }
            let tab = state.panes()[state.active()].active_tab();
            window.set_can_back(tab.history().can_back());
            window.set_can_forward(tab.history().can_forward());
            window.set_can_up(tab.location().above().is_some());
            window.set_in_archive(tab.location().holder().is_some());
            window.set_show_hidden(state.show_hidden());
            window.set_show_extensions(state.show_extensions());
            window.set_drag_default(ui_bridge::drag_default_number(state.drag_default()));
            window.set_move_undo_toast(state.move_undo_toast());
            window.set_ask_on_error(state.on_error() == OnError::Ask);
            window.set_pick_from_last(state.pick_start() == PickStart::Last);
            window.set_open_in(ui_bridge::open_in_number(state.open_in()));
            window.set_show_thumbnails(state.show_thumbnails());
            window.set_system_icons(state.system_icons());
            window.set_long_press(state.long_press());
            window.set_long_press_ms(i32::from(state.long_press_ms()));
            window.set_checkbox_select(state.checkbox_select());
            window.set_mark_split_names(state.mark_split_names());
            window.set_filter_by(ui_bridge::filter_by_number(state.filter_by()));
            window.set_filter_wrong(state.filter_wrong());
            ui_bridge::show_chips(&window, state.worn_chips());
            window.set_system_menu_first(state.system_menu_first());
            show_layout(&window, state.layout(), state.syncing());
            window.set_preview_fits(!state.preview_cramped());
            let list = state.subfolders().map(|list| (list.names(), list.cursor()));
            window.set_subfolders(ui_bridge::folder_menu(&self.subfolder_rows, list, true));
            // The active pane's own filter (another pane's, or none once the tab moved on).
            window.invoke_show_filter(state.filter_text().into());
            // The next drag carries the items the last press readied.
            let drag = state.drag_id();
            if self.shown_drag.replace(drag) != drag {
                window.set_drag_data(ui_bridge::drag_payload(drag));
            }
            for (tree, rows) in self.tree_rows.iter().enumerate() {
                rows.set_recent(recent_block(state, tree));
                rows.set_worn_head(state.has_worn().then(|| state.worn_folded()));
                rows.set_ejecting(&state.ejecting());
                rows.sync(&state.trees()[tree], state.places());
            }
            self.show_eject_notes(&window);
            window.set_tree_cursor(self.sidebar_cursor(state));
            self.show_preview(&window, state);
            window.set_quick_look(state.quick_look_open());
            self.show_item_icons(&window, state);
            ui_bridge::show_item_menu(&window, state.item_menu());
            let links = state.item_links();
            if self.shown_links.replace(links) != links {
                ui_bridge::show_item_links(&window, links, Os::CURRENT);
            }
            self.show_jobs(&window, state, true);
            self.show_dialog(&window, state);
        }
        // With no borrow of the state held: a window that shows or hides may call back.
        self.place_job_panel();
        self.bring_dialog_forward();
        for (side, row) in scrolls {
            self.scroll_to(side, row);
        }
        self.schedule_reads();
        self.follow_light();
    }

    /// Shows what the preview panel and quick look show, and the next frame of an animation when it
    /// is time for it ([`AppState::next_preview_frame`]). A window that does not show moves nothing.
    fn show_preview(&self, window: &MainWindow, state: &AppState) {
        window.set_preview(self.preview.view(
            state.preview(),
            state.show_extensions(),
            &self.tz.borrow(),
        ));
        self.show_player(window, state);
        self.documents.follow_place(state.quick_look_open());
        let visible = window.window().is_visible();
        let Some(due) = state.preview_frame_due().filter(|_| visible) else {
            return self.frame_timer.stop();
        };
        let id = self.id;
        let wait = due.saturating_duration_since(Instant::now());
        self.frame_timer
            .start(TimerMode::SingleShot, wait, move || {
                with(id, Controller::next_preview_frame);
            });
    }

    /// The next frame of the animation in quick look.
    fn next_preview_frame(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if let Some(state) = self.state.borrow_mut().as_mut() {
            state.next_preview_frame(Instant::now());
            self.show_preview(&window, state);
        }
    }

    /// The language of the run changed (I18N-01, [`i18n::switch`]): every window of this
    /// controller takes all its words again, in the new language. Each window's words of the
    /// screens (`Tr`, [`ui_bridge::speak`]): the main window's, the job panel's own window's and
    /// the tray icon's. Then every text Rust made for them, made again from what they show: the
    /// panes' rows (the name each checkbox says), tabs, path rows (the words of each `›`),
    /// columns and status lines, the sidebar's places and recent folders, the job panel's lines
    /// and heads and the tray icon's tooltip (a redraw), the dialog that shows and those that
    /// wait ([`AppState::reword`]: a confirmation, a list of failed items, the picker's
    /// folders), the rows of 내 PC, listed again from the places in every tab that shows it,
    /// and what is set once (the job panel's window title, the removal item of 보기 ▸ 설정, quick
    /// look's hint, the items of 링크 만들기). What the user typed and chose stays: a dialog's
    /// field keeps its text and its selection (its view keeps its number,
    /// `NameView.serial`), the lists their rows, selection and scroll. The notice or toast that
    /// shows goes, as its time would end, and is not made again (the rule, `docs/i18n.md` says
    /// what goes with it); a note of work still running stays and says itself again. The notice
    /// window shows only before or instead of the main window, never beside it: one made later
    /// speaks the new language.
    ///
    /// A text Rust adds to what a window shows must be made again here: made as the window is
    /// drawn, from what it shows (most are); kept by the state in every language
    /// ([`i18n::Spoken`]); or, when it is set once, set again above.
    pub fn reword(&self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        ui_bridge::speak(&window);
        ui_bridge::show_shortcuts(&window, Os::CURRENT);
        window.set_remove_app_title(words::remove_app_menu().into());
        ui_bridge::show_item_links(&window, self.shown_links.get(), Os::CURRENT);
        if let Some(own) = self.panel.window.borrow().as_ref() {
            ui_bridge::speak(own);
            own.set_window_title(words::job_window_title().into());
        }
        self.reword_photos();
        self.reword_text();
        self.reword_pdf();
        self.reword_compare();
        self.reword_dups();
        self.reword_usage();
        self.tray.reword();
        for pane in &self.panes {
            pane.reword();
        }
        for rows in &self.tree_rows {
            rows.invalidate();
        }
        self.pick.reword();
        self.properties.reword();
        for place in self.places.borrow_mut().iter_mut() {
            place.relabel();
        }
        // With no borrow of the state held: the notice's end comes back to the state. A note of
        // work still running stays, and the state has it say itself again.
        window.invoke_drop_notice();
        self.update(AppState::reword);
        // The lines Rust gave the menus of the apps and of the visit history (내 PC, "(기본)"),
        // in the new words, for the menu that may show them.
        self.retitle_menu_lines();
        // A menu that shows says its items in the new words, last: some are the window's own
        // (the names of the columns in 열 ▸ 열 순서), which it has in them only once the state
        // has said itself again.
        window.invoke_app_menu_reword();
    }

    /// What the rows of pane `side` show that is of the window, before they are made.
    fn ready_rows(&self, state: &AppState, side: usize) {
        let (models, tab) = (&self.panes[side], state.panes()[side].active_tab());
        models.set_show_extensions(state.show_extensions());
        models.set_mark_split_names(state.mark_split_names());
        self.show_cut(state, side);
        models.set_drives(tab.location(), state.places());
        models.know_labels(state.stickers());
    }

    /// The place in the list of the tree with the keys of the keyboard cursor, while it lies on
    /// a row of that tree, in the group of recent folders or on the head of the labels; -1 for none. Only the tree that
    /// has the keys shows it.
    fn sidebar_cursor(&self, state: &AppState) -> i32 {
        let rows = &self.tree_rows[state.tree_with_keys()];
        let display = match (state.tree_cursor_row(), state.recent_cursor()) {
            (Some(row), _) => rows.display_of(row),
            (None, Some(RecentAt::Worn)) if state.has_worn() => rows.recent_display(RecentAt::Worn),
            (None, Some(RecentAt::Worn)) => return -1,
            (None, Some(at)) if !state.recent_folders().is_empty() => rows.recent_display(at),
            _ => return -1,
        };
        i32::try_from(display).unwrap_or(-1)
    }

    /// What the measure worker found for the properties window: the window alone is drawn
    /// again, when it took it.
    fn measure_news(&self, news: MeasureNews) {
        self.properties_changed(|state| state.measure_news(news));
    }

    /// The measure worker ended the request with `generation` (`None`: it failed).
    fn measured(&self, generation: u64, tally: Option<Tally>) {
        self.properties_changed(|state| state.measured(generation, tally));
    }

    /// What the worker of the checksums told.
    fn hash_news(&self, news: HashNews) {
        self.properties_changed(|state| state.hash_news(news));
    }

    /// The worker of the checksums failed the request with `generation`.
    fn hashes_failed(&self, generation: u64) {
        self.properties_changed(|state| state.hashes_failed(generation));
    }

    /// Changes the state with `f`, a change of the properties window alone, and draws the
    /// window again when `f` says it changed.
    fn properties_changed(&self, f: impl FnOnce(&mut AppState) -> bool) {
        let changed = self.state.borrow_mut().as_mut().is_some_and(f);
        if changed
            && let Some(window) = self.window.upgrade()
            && let Some(state) = self.state.borrow().as_ref()
        {
            self.show_properties(&window, state);
            // The item may be known only now.
            self.show_item_icons(&window, state);
            self.schedule_icons();
        }
    }

    /// Hands a request to the newest-request worker it is for (the sorts, the pattern window's
    /// matches, the previews, the properties window's measure and checksums), or stops that
    /// worker's request.
    fn to_newest(&self, effect: Effect) {
        match effect {
            // A sort no thread can be started for comes back failed, and the state says so.
            Effect::Sort(request) => {
                let _ = self.sorter.submit(request);
            }
            // As a sort; the rows stay as they are then.
            Effect::Dress(request) => {
                let _ = self.dresser.submit(request);
            }
            // The walk sorts what it finds itself.
            Effect::SortFound { generation, sort } => {
                if let Some(ticket) = self.tickets.borrow().get(&generation) {
                    ticket.set_sort(sort);
                }
            }
            // As a sort; the pattern window says so.
            Effect::MatchNames(request) => {
                let _ = self.matcher.submit(request);
            }
            Effect::Preview(request) => {
                self.documents.leave_all_but(Some(request.generation));
                self.preview_on_worker(request);
            }
            Effect::StopPreview => {
                self.documents.leave_all_but(None);
                self.previewer.stop();
            }
            // As a sort; the properties window says so.
            Effect::Measure(request) => {
                let _ = self.measurer.submit(request);
            }
            Effect::StopMeasure => self.measurer.stop(),
            Effect::Hash(request) => {
                let _ = self.hasher.submit(request);
            }
            Effect::StopHashes => self.hasher.stop(),
            // `apply` sends only the requests above here.
            other => unreachable!("not a request for a newest-request worker: {other:?}"),
        }
    }

    /// Sets the view of the properties window, while there is one, when it changed since the
    /// last one set.
    fn show_properties(&self, window: &MainWindow, state: &AppState) {
        if let Some(properties) = state.properties()
            && let Some(view) = self.properties.view(properties, &self.tz.borrow())
        {
            window.set_properties_view(view);
        }
    }

    /// Shows the job panel and the toolbar's Undo, after a job's progress or state changed;
    /// `history`: 되돌리기 기록 too ([`redraws_history`]).
    fn redraw_jobs(&self, history: bool) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if let Some(state) = self.state.borrow().as_ref() {
            self.show_jobs(&window, state, history);
        }
    }

    fn show_jobs(&self, window: &MainWindow, state: &AppState, history: bool) {
        // The jobs a worker has taken up come first, then those that wait.
        let rows = state.job_rows();
        let (waiting, started): (Vec<_>, Vec<_>) =
            rows.iter().partition(|row| row.queued.is_some());
        // The box the panel draws a job's speed graph in, as the panel says it is.
        let graph = ui_bridge::graph_box(window);
        let view = |row: &jobs::JobRow| ui_bridge::job_row_view(row, graph);
        ui_bridge::set_rows(&self.panel.rows, started.into_iter().map(view).collect());
        ui_bridge::set_rows(&self.panel.queue, waiting.into_iter().map(view).collect());
        let menu = window.global::<ItemMenu<'_>>();
        menu.set_can_undo(state.can_undo());
        menu.set_can_redo(state.can_redo());
        window.set_notice_action_live(state.toast_button_live());
        let recent = state.recent_rows();
        ui_bridge::set_rows(
            &self.panel.recent,
            recent.iter().map(ui_bridge::recent_row_view).collect(),
        );
        let mut shown = self.panel.shown.borrow().clone();
        shown.recent_title = if recent.is_empty() {
            SharedString::new()
        } else {
            words::recent_head(recent.len()).into()
        };
        shown.recent_open = state.recent_open();
        if history {
            self.show_history(state, &mut shown);
        }
        (shown.line, shown.button) = state
            .panel_cursor()
            .map_or((-1, -1), |(line, button)| (number(line), number(button)));
        // Both places of the panel, whichever shows it.
        window.show_panel(&shown);
        if let Some(own) = self.panel.window.borrow().as_ref() {
            own.show_panel(&shown);
        }
        *self.panel.shown.borrow_mut() = shown;
        self.tray
            .follow(state.tray_view(rf_core::identity::DISPLAY_NAME));
        self.time_speeds(state.active_jobs() > 0);
    }

    /// The job panel's 되돌리기 기록: its head always, its rows while it is open.
    fn show_history(&self, state: &AppState, shown: &mut PanelShown) {
        let (undo, redo) = state.history_counts();
        let title = if undo + redo == 0 {
            String::new()
        } else {
            words::history_head(undo + redo)
        };
        shown.history_title = title.into();
        shown.history_open = state.history_open();
        let (rows, heads) = if state.history_open() {
            let view = state.history_view(&self.tz.borrow(), SystemTime::now());
            ui_bridge::history_rows(&view)
        } else {
            (Vec::new(), 0)
        };
        ui_bridge::set_rows(&self.panel.history, rows);
        shown.history_heads = heads;
    }

    /// Runs the timer of the speed graphs while jobs are under way (`active`), and stops it
    /// when none is: a sample every [`jobs::SPEED_SAMPLE_EVERY`].
    fn time_speeds(&self, active: bool) {
        let id = self.id;
        if !active {
            self.panel.speed_timer.stop();
        } else if !self.panel.speed_timer.running() {
            self.panel.speed_timer.start(
                TimerMode::Repeated,
                jobs::SPEED_SAMPLE_EVERY,
                move || {
                    with(id, Controller::sample_speeds);
                },
            );
        }
    }

    /// The timer of the speed graphs: the running jobs' speeds are sampled at the time it is
    /// now, and their rows drawn again when a graph has a new sample. A tick that comes while
    /// the state is borrowed (a turn of the event loop inside one of the system's own loops)
    /// is left out; the next one covers its time ([`jobs::SpeedSamples::sample`]).
    fn sample_speeds(&self) {
        let sampled = self.state.try_borrow_mut().is_ok_and(|mut state| {
            state
                .as_mut()
                .is_some_and(|state| state.sample_speeds(Instant::now()))
        });
        if sampled {
            self.redraw_jobs(false);
        }
    }

    /// The job panel's own window, while it shows.
    fn shown_job_window(&self) -> Option<JobWindow> {
        self.panel
            .window
            .borrow()
            .as_ref()
            .filter(|own| own.window().is_visible())
            .map(ComponentHandle::clone_strong)
    }

    /// Whether the job panel's own window is the one in front, with the keyboard. Never so for
    /// a window of another backend than winit's (the tests').
    fn job_window_active(&self) -> bool {
        let has_keys = self.panel.calls.get().has_keys;
        self.shown_job_window().is_some_and(|own| has_keys(&own))
    }

    /// Puts the job panel where the layout says (LAY-09): its own window shows while the panel
    /// is not under the panes, and hides when it is, while the main window is hidden behind
    /// the tray icon, and as the app ends. Called after a redraw with no borrow of the state
    /// held: the window is made, shown and hidden here, and may call back as it is. The window
    /// that shows becomes the main window's once the window system has made both
    /// ([`Controller::adopt_job_window`]): it then stays above the main window and gives the
    /// keyboard back to it. Where it cannot (Wayland), it keeps the front and the keyboard, as
    /// the system gives them: bringing the main window forward then would hide it behind a
    /// maximized main window.
    fn place_job_panel(&self) {
        // The app has one such window: while another window shows it, this one shows no job
        // panel, neither under its panes (its layout puts the panel in a window of its own)
        // nor in a window, and the one window shows every job. Asked of the other windows
        // with no borrow of this one's state held.
        let elsewhere = beside::job_window_elsewhere(self.id);
        let wanted = !elsewhere
            && self.state.borrow().as_ref().is_some_and(|state| {
                state.layout().jobs_window && !state.background() && !state.quitting()
            });
        let own = self
            .panel
            .window
            .borrow()
            .as_ref()
            .map(ComponentHandle::clone_strong);
        let shown = own.as_ref().is_some_and(|own| own.window().is_visible());
        if wanted == shown {
            return;
        }
        if !wanted {
            if let Some(own) = own {
                let _ = own.hide();
            }
            self.panel.owned.set(false);
            self.panel.hand_back.set(None);
            // Another window whose layout has it shows it now.
            beside::pass_job_window();
            return;
        }
        // The window that shows takes the keyboard, as the system gives it, until the window
        // system answers that it is the main window's: then the main window comes forward
        // again with the keys, and the panel's window stays above it. Until the answer, and
        // where it cannot be the main window's, the main window is not brought forward: that
        // would hide the panel's window behind it, all of it when the main window is
        // maximized. A click or F6 gives the keys back then.
        let opened = match own {
            Some(own) => own.show(),
            None => self.open_job_window(),
        };
        if opened.is_err() {
            // The panel goes back under the panes, and a notice says why.
            self.update(|state| {
                state.set_jobs_window(false);
                vec![Effect::Notice(words::job_window_failed().to_owned())]
            });
            return;
        }
        if let Some(own) = self.shown_job_window() {
            self.adopt_job_window(&own);
        }
    }

    /// The job panel's own window `own` shows: once it and the main window are there in the
    /// window system (winit makes a window as its event loop turns, after the show), it is
    /// asked to be the main window's ([`Controller::job_window_made`]). At every show, since
    /// macOS lets a child window go as it hides. Nothing comes of it for windows of another
    /// backend than winit's (the tests', which call [`Controller::job_window_made`]
    /// themselves).
    fn adopt_job_window(&self, own: &JobWindow) {
        let id = self.id;
        let show = self.panel.show.get().wrapping_add(1);
        self.panel.show.set(show);
        self.panel.owned.set(false);
        self.panel.hand_back.set(None);
        self.panel.touched.set(false);
        let Some(main) = self.window.upgrade() else {
            return;
        };
        let (own, main) = (own.as_weak(), main.as_weak());
        let _ = slint::spawn_local(async move {
            // Each winit window is let go as soon as it is known to be there, before the next
            // wait: a window held this way would stay on screen after a hide.
            let own_made = match own.upgrade() {
                Some(own) => made(own.window()).await,
                None => false,
            };
            let main_made = match main.upgrade() {
                Some(main) => made(main.window()).await,
                None => false,
            };
            if own_made && main_made {
                with(id, |c| c.job_window_made(show));
            }
        });
    }

    /// The job panel's own window and the main window are there in the window system, at the
    /// show `show` ([`Controller::adopt_job_window`]): the panel's window is asked to be the
    /// main window's ([`rf_platform::window::set_owner_then`]). The answer comes back to this
    /// thread ([`Controller::job_window_owned`]); until it does, the window is as it showed.
    /// Nothing for a show that is over.
    fn job_window_made(&self, show: u64) {
        if show != self.panel.show.get() {
            return;
        }
        let (Some(own), Some(main)) = (self.shown_job_window(), self.window.upgrade()) else {
            return;
        };
        let calls = self.panel.calls.get();
        let back = calls.post;
        let id = self.id;
        let told: Told = Box::new(move |answer| {
            let owned = answer.is_ok();
            back(id, Box::new(move |c| c.job_window_owned(show, owned)));
        });
        (calls.set_owner)(&own, &main, told);
    }

    /// The window system's answer for the show `show` of the job panel's own window
    /// ([`Controller::job_window_made`]): `owned` or not. Owned, the window stays above the main window (a
    /// maximized one too), leaves the taskbar, and the keyboard, which the system gave the
    /// panel's window as it showed, goes back to the main window, or to the window the start
    /// puts in front ([`Controller::keys_home`]): the window opens without taking the keys, and
    /// F6 gives them to it. Where the system gives a new window the keys
    /// later (X11), they go back as it does ([`Controller::job_window_focused`]). Not when the
    /// user has pressed a mouse button or a key in the panel's window since it showed
    /// ([`Controller::job_window_touched`]), as before an answer that comes late (a slow X
    /// server): the keys stay where the user put them. Refused (Wayland), or for a show that
    /// is over, nothing: the window stands on its own and keeps the keys it took, as before.
    fn job_window_owned(&self, show: u64, owned: bool) {
        if show != self.panel.show.get() || !owned {
            return;
        }
        let Some(own) = self.shown_job_window() else {
            return;
        };
        let calls = self.panel.calls.get();
        self.panel.owned.set(true);
        (calls.leave_taskbar)(&own);
        if self.panel.touched.get() {
            // The user has pressed in the window since it showed: the keys are theirs.
            return;
        }
        if (calls.has_keys)(&own) {
            if let Some(home) = self.keys_home() {
                (calls.focus)(&home);
            }
        } else {
            self.panel
                .hand_back
                .set(Instant::now().checked_add(HAND_BACK));
        }
    }

    /// The job panel's own window came to the front with the keys at `now` (winit's
    /// `Focused`): owned, and given them by the system as it showed, after the app's answer
    /// ([`PanelPlace::hand_back`]), it gives them back to the main window, once. Not at once:
    /// the focus a click into the window brings comes before the click's press, in the same
    /// batch of events, so the keys go back as that batch is done, and only where nothing in
    /// it pressed in the window ([`Controller::job_window_hand_back`]).
    fn job_window_focused(&self, now: Instant) {
        let id = self.id;
        // Its main window is the active one then, as by its own focus (LAY-07); not while the
        // start puts another window in front, to which the keys go back.
        if windows::start_front().is_none_or(|front| front == id) {
            windows::activate(id);
        }
        let Some(until) = self.panel.hand_back.take() else {
            return;
        };
        if now > until || !self.panel.owned.get() {
            return;
        }
        let show = self.panel.show.get();
        // The event loop runs timers as it starts its next turn, after this batch of events.
        slint::Timer::single_shot(Duration::ZERO, move || {
            with(id, |c| c.job_window_hand_back(show));
        });
    }

    /// The batch of events in which the job panel's own window, at its show `show`, came to the
    /// front is done ([`Controller::job_window_focused`]): the keys go back to the main window
    /// unless the user pressed a mouse button or a key in the panel's window (a click, whose
    /// focus came first), or it was hidden or shown again.
    fn job_window_hand_back(&self, show: u64) {
        if show != self.panel.show.get() || !self.panel.owned.get() || self.panel.touched.get() {
            return;
        }
        if let Some(home) = self.keys_home() {
            (self.panel.calls.get().focus)(&home);
        }
    }

    /// The main window the job panel's own window gives the keys back to: its own, but while
    /// the start puts another window in front ([`windows::start_front`]), that one.
    fn keys_home(&self) -> Option<MainWindow> {
        match windows::start_front() {
            Some(front) if front != self.id => with(front, |c| c.window.upgrade()).flatten(),
            _ => self.window.upgrade(),
        }
    }

    /// The user pressed a mouse button or a key in the job panel's own window: the keys are
    /// where the user put them until its next show. The window system's answer, however late
    /// it comes (a slow X server), and the system's focus after it leave them there
    /// ([`Controller::job_window_owned`]). The front is the user's from now on, and the panel's
    /// own main window is the active one (LAY-07), even where its focus, which came first, left
    /// that to the window the start put in front ([`Controller::job_window_focused`]).
    fn job_window_touched(&self) {
        self.panel.touched.set(true);
        self.panel.hand_back.set(None);
        windows::user_pressed();
        windows::activate(self.id);
    }

    /// Makes the job panel's own window and shows it: with the models the panel under the
    /// panes has, what else it showed last, the theme, the density and the size of text of the
    /// main window, and the same handlers, where it was when it last had a place of its own
    /// ([`Controller::place_job_window`]). Its close button puts the panel back under the panes
    /// ([`Controller::dock_jobs`]).
    fn open_job_window(&self) -> Result<(), slint::PlatformError> {
        let id = self.id;
        let own = ui_bridge::new_job_window()?;
        own.set_window_title(words::job_window_title().into());
        ui_bridge::follow_theme(&own);
        let look = self.look.get();
        own.set_theme_choice(theme_number(look.theme));
        own.set_density(density_number(look.density));
        own.set_font_scale(i32::from(look.font_scale.percent()));
        own.invoke_show_theme();
        // The keys of 위로 and 아래로, which each window that shows the panel has for itself.
        ui_bridge::show_panel_shortcuts(&own, Os::CURRENT);
        own.take_models(&self.panel);
        own.show_panel(&self.panel.shown.borrow());
        // Under a dialog of the main window the panel waits, wherever it shows.
        let blocked = self
            .shown_modal
            .borrow()
            .as_ref()
            .is_some_and(|(kind, _, _)| *kind != DialogKind::None);
        own.set_blocked(blocked);
        own.connect_panel(self.id);
        own.on_blocked_clicked(move || {
            with(id, Controller::show_main_window);
        });
        own.window().on_close_requested(move || {
            with(id, Controller::dock_jobs);
            CloseRequestResponse::HideWindow
        });
        let mut held = HeldKeys::default();
        own.window().on_winit_window_event(move |window, event| {
            held.before(window, event);
            match event {
                // As the main window does: coming to the front, it looks at the system's high
                // contrast setting again, for both windows.
                // Given the keys as it showed, owned, it gives them back, unless the focus is a
                // click's (its press comes next, in the same batch of events).
                // Its main window is the active one then, as by its own focus (LAY-07).
                WinitEvent::Focused(true) => {
                    let now = Instant::now();
                    with(id, |c| {
                        c.job_window_focused(now);
                        c.look_at_system_theme();
                    });
                }
                // The user's press or key: the keys stay where the user put them. Not the
                // presses winit makes up for the keys held as the window takes the keys.
                WinitEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                } => {
                    with(id, Controller::job_window_touched);
                }
                WinitEvent::KeyboardInput {
                    event,
                    is_synthetic: false,
                    ..
                } if event.state.is_pressed() => {
                    with(id, Controller::job_window_touched);
                }
                // The settings keep its place and size, and it opens there again (LAY-09).
                WinitEvent::Moved(at) => {
                    let corner = (at.x, at.y);
                    with(id, |c| c.job_window_moved(corner));
                }
                WinitEvent::Resized(size) => {
                    let size = size.to_logical::<f32>(f64::from(window.scale_factor()));
                    let size = slint::LogicalSize::new(size.width, size.height);
                    with(id, |c| c.job_window_resized(size));
                }
                _ => {}
            }
            EventResult::Propagate
        });
        *self.panel.window.borrow_mut() = Some(own.clone_strong());
        // Where it was last, before the window system makes it.
        self.place_job_window(&own);
        own.show()
    }

    /// The close button of the job panel's own window: the panel shows under the panes again,
    /// and the settings keep that.
    fn dock_jobs(&self) {
        self.update(|state| {
            state.set_jobs_window(false);
            Vec::new()
        });
    }

    /// A window opened over the main window while the job panel's own window had the keys (its
    /// 자세히 or 로그 저장…, or a job's question): the main window, where it shows, comes to the
    /// front. Called after a redraw, with no borrow of the state held.
    fn bring_dialog_forward(&self) {
        if self.panel.dialog_opened.take() && self.job_window_active() {
            self.show_main_window();
        }
    }

    /// The main window comes to the front, with the keyboard: for the dialog that shows over
    /// it, from the job panel's own window, and when that window's panel is dimmed under a
    /// dialog and clicked. Where the panel's window is the main window's, it stays above it
    /// still ([`Controller::job_window_owned`]). Nothing for a window of another backend than
    /// winit's (the tests'), and nothing while the main window is hidden.
    fn show_main_window(&self) {
        if let Some(window) = self.window.upgrade() {
            (self.panel.calls.get().focus)(&window);
        }
    }

    /// The viewer of the file that `effect` names opens.
    fn open_viewer(&self, effect: Effect) {
        match effect {
            Effect::ShowText(path) => self.show_text(path),
            Effect::ShowPdf(path) => self.show_pdf(path),
            _ => {}
        }
    }

    /// The windows of the viewers and those about whole folders close, and what plays ends.
    fn close_viewers(&self) {
        self.player.close();
        self.close_photos();
        self.close_text();
        self.close_pdf();
        self.close_compare();
        self.close_dups();
        self.close_usage();
    }

    /// The window hides, as the app ends after its event loop, as it closes, and behind the tray
    /// icon. Its viewers close.
    pub fn hide_window(&self) {
        self.close_viewers();
        if let Some(window) = self.window.upgrade() {
            let _ = window.hide();
        }
        tray::follow_dock();
    }

    /// The window's drop target goes on the handle the window has now, unless it is there
    /// already ([`DropTarget::follow`]).
    fn follow_window(&self) {
        self.drop_target.follow(self.owner());
    }

    /// The app's window, for the dialogs of the system to belong to ([`ui_bridge::owner_of`]).
    fn owner(&self) -> Owner {
        self.window
            .upgrade()
            .map_or(Owner::NONE, |window| ui_bridge::owner_of(&window))
    }

    /// Whether the app is the one in front, with the keyboard in the main window or in the
    /// job panel's own: not while it is hidden or minimized, or another app's window is in
    /// front. A window of another backend than winit's (the tests') counts as in front.
    fn window_active(&self) -> bool {
        self.job_window_active()
            || self.window.upgrade().is_none_or(|window| {
                window
                    .window()
                    .with_winit_window(slint::winit_030::winit::window::Window::has_focus)
                    .unwrap_or(true)
            })
    }

    /// Carries out what the window asks of the desktop outside it: a notification of the
    /// system; the window hiding while the app goes on behind the tray icon, once that shows; or
    /// the window showing again, in front (the redraw takes the icon away, unless the app is
    /// resident).
    fn desktop(&self, effect: Effect) {
        match effect {
            Effect::Notify(notice) => self.notifier.notify(notice),
            Effect::ToTray => self.hide_in_tray(),
            Effect::FromTray => self.show_in_front(),
            Effect::Eject { roots, name } => self.eject(roots, name),
            Effect::CloseEjectNote(disk) => self.eject_note_closed(disk),
            _ => {}
        }
    }

    /// Reads again on a worker thread the free space of the folders of `tabs`, for the tabs
    /// that still have the generation each comes with, and of the drives `drives`.
    fn read_space(&self, tabs: Vec<(u64, VPath)>, drives: Vec<VPath>) {
        let id = self.id;
        let loader = self.loader.clone();
        spawn_worker(id, "rf-ui-space", move || {
            for (generation, path) in tabs {
                if let Some(available) = loader.free_space(&path) {
                    let event = LoadEvent::Space {
                        generation,
                        available,
                    };
                    post(id, move |c| c.loaded(event));
                }
            }
            for drive in drives {
                if let Ok(space) = rf_platform::disk_space(&drive) {
                    post(id, move |c| c.drive_space(&drive, space));
                }
            }
        });
    }

    fn folders_rest(&self) -> bool {
        self.state
            .borrow()
            .as_ref()
            .is_some_and(AppState::folders_rest)
    }

    /// Starts the listing `effect` asks for (a tab's folder, the folders of a folder of a tree,
    /// or the names of a list of the address bar) on the loader; it comes back to
    /// `Controller::list_told`.
    fn list(&self, effect: Effect) {
        let (id, since) = (self.id, self.stickers.now());
        let loaded = move |event: LoadEvent| post(id, move |c| c.list_told(event, since));
        let (generation, ticket) = match effect {
            // 내 PC lists the sidebar's drives, which the state has: no look at the disks.
            Effect::Load(request)
                if crate::format::shell_place_at(&request.path)
                    == Some(rf_vfs::ShellPlace::Computer) =>
            {
                let generation = request.generation;
                post(id, move |c| {
                    c.update(|state| state.list_computer(generation));
                });
                return;
            }
            // The window waits behind the tray icon: the folder is listed as it shows again.
            Effect::Load(_) if self.folders_rest() => return,
            Effect::Load(mut request) => {
                request.stickers = Snapshot(self.stickers.all());
                let (desk, folder) = (self.counter.desk.clone(), request.path.clone());
                let loaded = move |event: LoadEvent| {
                    sums::follow_disk(&desk, &folder, &event);
                    loaded(event);
                };
                (request.generation, self.loader.request(request, loaded))
            }
            Effect::LoadChildren(request) => (
                request.generation,
                self.loader.list_folders(request, loaded),
            ),
            Effect::ListNames(request) => {
                (request.generation, self.loader.list_names(request, loaded))
            }
            _ => return,
        };
        self.tickets.borrow_mut().insert(generation, ticket);
    }

    /// Writes the log of the job that left `report` into `folder` on a worker thread, named by
    /// the job and the time it started here ([`jobs::log_name`]), and hands the name it was
    /// written under, or why not, to the state.
    fn save_log(&self, report: jobs::SharedReport, folder: VPath) {
        let id = self.id;
        let tz = self.tz.borrow().clone();
        spawn_worker(id, "rf-ui-log", move || {
            let name = jobs::log_name(&report.0, &tz);
            let saved = match folder.as_local() {
                Some(folder) => jobs::save_log(&report.0, folder, &name)
                    .map(|path| {
                        path.file_name()
                            .map_or(name, |name| name.to_string_lossy().into_owned())
                    })
                    .map_err(|error| jobs::log_error(folder, error)),
                None => Err(rf_core::ErrorKind::Unsupported),
            };
            post(id, move |c| c.update(|state| state.log_saved(saved)));
        });
    }

    /// The window that asks for a name.
    fn show_name(&self, window: &MainWindow, dialog: &NameDialog) {
        // Another item than the one shown: the window starts again with its name.
        let same = matches!(
            self.shown_modal.borrow().as_ref(),
            Some((_, Some(Modal::Name(shown)), _)) if shown.purpose == dialog.purpose
        );
        if !same {
            self.name_serial.set(self.name_serial.get().wrapping_add(1));
        }
        window.set_name_view(ui_bridge::name_view(dialog, self.name_serial.get()));
    }

    /// Sets the view of the destination picker, and says whether there is one.
    fn show_picker(&self, window: &MainWindow, state: &AppState) -> bool {
        let Some(picker) = state.shown_picker() else {
            return false;
        };
        let found = state.pick_found();
        window.set_pick_view(self.pick.view(
            picker,
            state.pick_tree(),
            found.as_deref(),
            &state.pick_places(),
        ));
        true
    }

    /// Shows the dialog of the state, setting its view before its kind (the dialog reads the
    /// view when it opens), and only when it changed. The destination picker's view is set at
    /// every redraw while it is on screen, under another dialog too: its tree and what a
    /// worker found at its target change without a change of the dialog.
    fn show_dialog(&self, window: &MainWindow, state: &AppState) {
        let kind = ui_bridge::dialog_kind(state.modal(), state.quitting());
        // The job panel in its own window waits for the dialog, as the one under the panes.
        if let Some(own) = self.panel.window.borrow().as_ref() {
            own.set_blocked(kind != DialogKind::None);
        }
        // Its view changes without a change of the dialog, and is set before it shows.
        self.show_properties(window, state);
        self.show_ai(window, state);
        let has_picker = self.show_picker(window, state);
        // The picker goes under the other dialog before that one shows, and comes on top
        // after it is the dialog again, so that it stays one picker all along.
        let behind = has_picker && kind != DialogKind::Pick;
        if behind {
            window.set_pick_behind(true);
        }
        let now = (kind, state.modal().cloned(), formats::written_by());
        if self.shown_modal.borrow().as_ref() == Some(&now) {
            if !behind {
                window.set_pick_behind(false);
            }
            return;
        }
        let tz = self.tz.borrow();
        let same = self
            .shown_modal
            .borrow()
            .as_ref()
            .is_some_and(|(shown_kind, shown, _)| {
                *shown_kind == kind && same_question(shown.as_ref(), now.1.as_ref())
            });
        if !same {
            self.dialog_serial
                .set(self.dialog_serial.get().wrapping_add(1));
        }
        let serial = self.dialog_serial.get();
        match &now.1 {
            _ if kind == DialogKind::Closing => {
                window.set_closing_text(closing_text(state).into());
            }
            Some(Modal::Name(dialog)) => self.show_name(window, dialog),
            Some(Modal::Confirm(confirm)) => {
                window.set_confirm_view(ui_bridge::confirm_view(confirm, serial));
            }
            Some(Modal::Failures(failures)) => {
                window.set_message_view(ui_bridge::message_view(failures, serial));
            }
            Some(Modal::Recovery(recovery)) => {
                window.set_recovery_view(ui_bridge::recovery_view(recovery, &tz, serial));
            }
            Some(Modal::Conflict(question)) => {
                window.set_conflict_view(ui_bridge::conflict_view(question, &tz));
            }
            Some(Modal::Error(question)) => {
                window.set_error_view(ui_bridge::error_view(question));
            }
            Some(Modal::Preflight(question)) => {
                window.set_preflight_view(ui_bridge::preflight_view(question, serial));
            }
            Some(Modal::Password(dialog)) => {
                window.set_password_view(ui_bridge::password_view(dialog));
            }
            Some(Modal::Pack(draft)) => {
                window.set_pack_view(ui_bridge::pack_view(draft));
            }
            Some(Modal::Convert(draft)) => {
                window.set_convert_view(ui_bridge::convert_view(draft));
            }
            Some(Modal::Tags(_) | Modal::LabelNames(_)) => {
                tagging::show(window, now.1.as_ref(), serial);
            }
            Some(Modal::Pattern(dialog)) => {
                window.set_pattern_view(ui_bridge::pattern_view(dialog));
            }
            Some(Modal::Search(dialog)) => {
                let label = state.search_label_name(dialog.form.label);
                window.set_search_view(ui_bridge::search_view(dialog, &label));
            }
            Some(Modal::Batch(batch)) => {
                window.set_batch_view(self.batch.view(batch));
            }
            // Set above.
            Some(Modal::Pick(_) | Modal::Ai(_) | Modal::Properties) | None => {}
        }
        window.set_dialog(kind);
        if kind != DialogKind::Pack {
            pack::forget_texts(window);
        }
        if kind != DialogKind::Convert {
            convert::forget_texts(window);
        }
        if !behind {
            window.set_pick_behind(false);
        }
        if !matches!(kind, DialogKind::None | DialogKind::Closing) {
            self.panel.dialog_opened.set(true);
        }
        *self.shown_modal.borrow_mut() = Some(now);
    }
}

/// What shows while the app ends: why it takes a while.
fn closing_text(state: &AppState) -> String {
    if state.removing() {
        words::removing()
    } else if state.installing() {
        words::update_starting().to_owned()
    } else {
        words::closing().to_owned()
    }
}

/// Whether the dialog `now` asks what `shown` asked, in other words perhaps: the language
/// changed (I18N-01), a confirmation's checkbox flipped, or something was typed in a window about
/// labels and tags. Then its keys stay where they were; any other change starts it again
/// (`dialog_serial`).
fn same_question(shown: Option<&Modal>, now: Option<&Modal>) -> bool {
    let (Some(shown), Some(now)) = (shown, now) else {
        return shown.is_none() && now.is_none();
    };
    if tagging::both(shown, now) {
        return true;
    }
    let mut reworded = shown.clone();
    reworded.reword();
    if let (Modal::Confirm(before), Modal::Confirm(after)) = (&mut reworded, now) {
        before.checked = after.checked;
    }
    reworded == *now
}

/// The modifier keys that are down are other ones now.
fn winit_modifiers(state: ModifiersState, id: WindowId) {
    // ⌘ with the wheel on macOS, Ctrl elsewhere, changes the icons' size.
    let zoom = if cfg!(target_os = "macos") {
        state.super_key()
    } else {
        state.control_key()
    };
    with(id, |c| {
        c.modifiers_changed(ui_bridge::drag_mods(state));
        c.zoom_key(zoom);
    });
}

/// The window `id` came to the front: it is the active one from now on (a second start shows
/// it, the engine's questions go to it), the trash it shows is listed again, and the theme of
/// the system's setting is looked at again (the system does not always tell the window that
/// high contrast turned on or off).
fn window_focused(id: WindowId) {
    windows::came_forward(id);
    windows::activate(id);
    with(id, |c| {
        c.update(AppState::window_focused);
        c.look_at_system_theme();
        c.light_in_front(true);
        c.sums_wake();
    });
}

/// The sort worker of the window `id`: what it sorted goes to that window's state.
fn sorter_for(id: WindowId) -> Sorter {
    sorter::sorter(move |outcome| {
        post(id, move |c| {
            c.update(|state| match outcome {
                Outcome::Done(sorted) => state.sorted(sorted),
                Outcome::Failed((generation, serial)) => state.sort_failed(generation, serial),
            });
        });
    })
}

/// What opens the folder under a drag that rests over it, for the window `id`.
fn spring_for(id: WindowId) -> Spring {
    Spring::new(move |spot| {
        with(id, |c| c.spring_due(spot));
    })
}

/// What takes the files that other apps drop on the window `id`.
fn drop_target_for(id: WindowId) -> DropTarget<DropRegistration> {
    DropTarget::new(move |owner| dnd::register_drop_target(owner, Rc::new(WindowDrops(id))))
}

/// The worker that reads and writes the clipboard for the window `id`.
fn clipper_for(id: WindowId) -> Clipper {
    Clipper::start(Arc::new(OsClipboard), Os::CURRENT, move |done| {
        post(id, move |c| c.clipboard_done(done));
    })
}

/// The worker that makes the tables of what the rows wear for the window `id`, as [`sorter_for`].
fn dresser_for(id: WindowId) -> Dresser {
    dresser::dresser(move |outcome| {
        post(id, move |c| {
            c.update(|state| match outcome {
                Outcome::Done(dressed) => state.dressed(dressed),
                Outcome::Failed((generation, serial)) => state.dress_failed(generation, serial),
            });
        });
    })
}

/// The worker that matches names to a pattern for the window `id`, as [`sorter_for`].
fn matcher_for(id: WindowId) -> Matcher {
    matcher::matcher(move |outcome| {
        post(id, move |c| {
            c.update(|state| match outcome {
                Outcome::Done(matched) => state.pattern_matched(matched),
                Outcome::Failed(generation) => state.pattern_failed(generation),
            });
        });
    })
}

/// The worker of the previews: it reads through `vfs` and hands what it made to the controller, from
/// its thread.
fn previewer(id: WindowId, vfs: rf_vfs::Vfs) -> Previewer {
    Previewer::new(
        PREVIEW_DELAY,
        move |request, cancel| preview::make_preview(request, &vfs, cancel),
        move |previewed| {
            post(id, move |c| {
                c.update(|state| state.previewed(previewed, Instant::now()));
            });
        },
    )
}

/// The measure worker of the properties window: it reads through `vfs` and hands what it finds to
/// the controller, from its thread.
fn measurer(id: WindowId, vfs: rf_vfs::Vfs) -> Measurer {
    properties::measurer(
        move |request, cancel| {
            crate::properties::measure(request, &vfs, cancel, PROGRESS_GAP, &mut |news| {
                post(id, move |c| c.measure_news(news));
            })
        },
        move |outcome| {
            post(id, move |c| match outcome {
                Outcome::Done((generation, tally)) => c.measured(generation, Some(tally)),
                Outcome::Failed(generation) => c.measured(generation, None),
            });
        },
    )
}

/// The worker of the checksums of the properties window, as [`measurer`].
fn hasher(id: WindowId, vfs: rf_vfs::Vfs) -> Hasher {
    properties::hasher(
        move |request, cancel| {
            hashing::hash_files(
                request,
                &vfs,
                cancel,
                HASH_CHUNK,
                PROGRESS_GAP,
                &mut |news| {
                    post(id, move |c| c.hash_news(news));
                },
            )
        },
        move |outcome| {
            // A request that ended has told of every file already.
            if let Outcome::Failed(generation) = outcome {
                post(id, move |c| c.hashes_failed(generation));
            }
        },
    )
}

/// Shows `layout` in the window, and whether navigation sync is on (`sync`, for the 보기
/// menu's mark).
fn show_layout(window: &MainWindow, layout: Layout, sync: bool) {
    window.set_dual_pane(layout.dual);
    window.set_stacked(layout.stacked);
    window.set_split_share(layout.share());
    window.set_show_tree(layout.tree != TreeMode::Hidden);
    window.set_tree_per_pane(layout.tree == TreeMode::PerPane);
    window.set_show_preview(layout.preview);
    window.set_jobs_window(layout.jobs_window);
    window.set_show_toolbar(layout.toolbar);
    window.set_sync_navigation(sync);
}

/// The number Slint uses for pane `side`.
fn side_number(side: usize) -> i32 {
    i32::from(side == RIGHT)
}

/// The number Slint uses for tree `tree`: 0 the shared one or the left pane's, 1 the right
/// pane's.
fn tree_number(tree: usize) -> i32 {
    i32::from(tree == RIGHT)
}

/// The tree Slint's number `tree` names ([`tree_number`]).
fn tree_index(tree: i32) -> usize {
    if tree == 1 { RIGHT } else { LEFT }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings;
    use crate::settings::{Density, ThemeChoice};
    use crate::stickers::tests::{give, items};
    use crate::stickers::{Label, Stickers};

    /// The longest a test waits for the job engine, and its journal's threads, to end
    /// ([`Jobs::close_down_with_grace`]).
    const ENGINE_END: Duration = Duration::from_secs(10);

    /// The engine of the jobs, with its journal below `folder`; it tells of nothing.
    fn engine_in(folder: &std::path::Path) -> Jobs {
        Jobs::start(
            rf_vfs::Vfs::with_local_and_shell(),
            &folder.join("journal"),
            |_| {},
            |_| false,
        )
        .expect("the engine")
    }

    #[test]
    fn a_menu_choice_trusts_the_system_s_keys_where_it_tells_them() {
        // A Shift the window heard pressed and never heard released is no Shift on Windows and
        // macOS, where the system says what is held now; and a Shift held counts there.
        for os in [Os::Windows, Os::MacOs] {
            assert!(!menu_choice_shift(os, false, true), "{os:?}");
            assert!(menu_choice_shift(os, true, false), "{os:?}");
            assert!(menu_choice_shift(os, true, true), "{os:?}");
            assert!(!menu_choice_shift(os, false, false), "{os:?}");
        }
        // Elsewhere the system says nothing, and the window's own hearing is all there is.
        assert!(menu_choice_shift(Os::Other, false, true));
        assert!(!menu_choice_shift(Os::Other, false, false));
    }

    #[test]
    fn a_progress_tick_does_not_judge_the_history_again() {
        use rf_jobs::{JobId, JobState, Progress};
        let id = JobId(1);
        assert!(!redraws_history(&JobEvent::Progress {
            id,
            progress: Progress::default(),
        }));
        // A job that starts or stops can change whether an undo may start.
        assert!(redraws_history(&JobEvent::State {
            id,
            state: JobState::Running,
        }));
        assert!(redraws_history(&JobEvent::Queue { order: vec![id] }));
    }

    #[test]
    fn an_end_writes_the_settings_then_shuts_the_engine_down_and_waits_for_the_notice() {
        // The end of the window's close button and the end when the system ends the event
        // loop under the app (macOS ⌘Q, the Dock's 종료) do the same work.
        let dir = tempfile::tempdir().expect("a temporary folder");
        let jobs = engine_in(dir.path());
        let config = dir.path().join("config");
        let saver = Saver::new(config.clone(), true);
        let collections = KeptCollections::new(Collections::default(), true, &saver);
        assert!(collections.last().is_none(), "nothing changed");
        collections.change(Arc::default());
        // Labels whose file was not read before the app ends.
        let data = dir.path().join("data");
        let stickers = Rc::new(KeptStickers::new(data.clone()));
        stickers.change(|all| {
            let mut names = [const { None }; 7];
            names[0] = Some("중요".to_owned());
            all.name_labels(names);
        });
        // A notification on its way to the system.
        let (sent, shown) = std::sync::mpsc::channel();
        let notifier = OsNotifier::new(move |title, _| {
            let _ = sent.send(title.to_owned());
            Ok(())
        });
        notifier.notify(crate::notify::Notice {
            title: "복사를 마쳤습니다".to_owned(),
            body: String::new(),
        });
        assert!(!jobs.is_closed());
        // A file of an archive was opened from its copy.
        let files = Files::new(&dir.path().join("inside"));
        let copied = files.folder_for_copy().expect("a folder");
        // The clipboard's worker answers the emptying of a cancelled cut late, but within the
        // wait.
        let (answer, cleared) = std::sync::mpsc::channel();
        let answering = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let _ = answer.send(Ok(true));
        });
        end_work(End {
            jobs: jobs.clone(),
            saver: saver.clone(),
            notifier: notifier.clone(),
            last: Some("theme = \"dark\"\n".to_owned()),
            collections: collections.last(),
            stickers: stickers.end(),
            cleared: vec![cleared],
            network: Stopping::default(),
            files: files.clone(),
        });
        answering.join().expect("the answer");
        assert!(jobs.is_closed());
        assert!(!copied.exists());
        // Shown, however long the system took (the end waits for it a while, `NOTICE_WAIT`).
        assert_eq!(
            shown.recv_timeout(Duration::from_secs(30)).as_deref(),
            Ok("복사를 마쳤습니다")
        );
        assert_eq!(
            std::fs::read_to_string(config.join(settings::FILE_NAME)).expect("the settings"),
            "theme = \"dark\"\n"
        );
        assert!(crate::collections::FILE.path(&config).is_file());
        let labels = crate::stickers::file::load(&data).stickers;
        let red = Label::Red;
        assert_eq!(labels.label_name(red), Some("중요"));
        // Without a text to write (taken by an end before), and with a clipboard that never
        // answers two windows' cuts, it waits a moment for the clipboard and ends the engine.
        let (_never, unanswered) = std::sync::mpsc::channel();
        let (_nor, unanswered_too) = std::sync::mpsc::channel();
        let started = Instant::now();
        end_work(End {
            jobs: jobs.clone(),
            saver,
            notifier,
            last: None,
            collections: None,
            stickers: None,
            cleared: vec![unanswered, unanswered_too],
            network: Stopping::default(),
            files,
        });
        assert!(started.elapsed() >= CLEAR_AT_END);
        assert!(jobs.is_closed());
    }

    #[test]
    fn the_end_at_the_loop_s_exit_waits_for_the_end_under_way_or_does_it_once() {
        use std::cell::Cell;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let runs = Arc::new(AtomicUsize::new(0));
        let work = || {
            let runs = Arc::clone(&runs);
            move || {
                runs.fetch_add(1, Ordering::SeqCst);
            }
        };
        let made = Cell::new(false);
        let making = || {
            made.set(true);
            work()
        };

        // The close button's end is under way: its worker is the one to wait for, and no other
        // end is made.
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let under_way = std::thread::Builder::new()
            .name("under way".to_owned())
            .spawn(move || {
                let _ = gate.recv();
            })
            .expect("a thread");
        let handed = end_once(Some(under_way), false, making, |_| {
            panic!("no second worker")
        })
        .expect("the worker under way");
        assert_eq!(handed.thread().name(), Some("under way"));
        go.send(()).expect("the worker");
        handed.join().expect("the worker");
        assert!(!made.get());

        // The end is done (the engine is closed): nothing.
        let making = || {
            made.set(true);
            work()
        };
        assert!(end_once(None, true, making, |_| panic!("no worker")).is_none());
        assert!(!made.get());
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        // Else the end runs once on a worker of its own.
        let worker = end_once(None, false, work, |job| {
            std::thread::Builder::new().spawn(job)
        })
        .expect("a worker");
        worker.join().expect("the worker");
        assert_eq!(runs.load(Ordering::SeqCst), 1);

        // No worker can start: it runs once here, before the call returns.
        let refused = end_once(None, false, work, |_job| {
            Err(std::io::Error::other("no threads left"))
        });
        assert!(refused.is_none());
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    /// LAY-07: the start opens every window the settings keep, in their order, each at its own
    /// place and size (one off every screen where the system puts a new window), with its own
    /// layout and tabs; the one active last is the window the app made, the list's active one,
    /// and takes the keyboard after the others show before it.
    #[test]
    fn the_start_opens_every_window_of_the_settings_in_their_order_with_its_own_part() {
        use crate::settings::{SessionPane, WindowSession};

        i_slint_backend_testing::init_no_event_loop();
        windows::clear();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let root = dir.path().canonicalize().expect("the folder's real path");
        let jobs = engine_in(&root);
        let tab = |name: &str| VPath::local(root.join(name)).expect("a local path");
        let part = |x: i32, dual: bool, name: &str| {
            let mut part = WindowSession {
                window: Some((900, 700)),
                window_at: Some((x, 50)),
                ..WindowSession::default()
            };
            let mut layout = Layout::default();
            layout.dual = dual;
            part.set_session(&Session {
                panes: [
                    SessionPane {
                        tabs: vec![tab(name)],
                        ..SessionPane::default()
                    },
                    SessionPane::default(),
                ],
                layout,
                ..Session::default()
            });
            part
        };
        let wanted = [(10, true, "a"), (400, false, "b"), (5000, true, "c")];
        let settings = Settings {
            windows: wanted
                .iter()
                .map(|&(x, dual, name)| part(x, dual, name))
                .collect(),
            active_window: 1,
            ..Settings::default()
        };
        let shared = Shared::new(
            jobs.clone(),
            Files::new(&root.join("inside")),
            settings.clone(),
            Saver::new(root.join("config"), true),
        );
        let window = ui_bridge::new_main_window().expect("the window");

        let (active, opened) = open_windows(&window, &settings, &shared, None);

        let ids: Vec<WindowId> = opened.iter().map(|(id, ..)| *id).collect();
        assert_eq!(windows::in_order(), ids);
        assert_eq!(ids.get(1), Some(&active));
        assert_eq!(windows::active(), Some(active));
        assert!(!window.get_dual_pane(), "the window made is the active one");
        for ((id, _, session), (x, dual, name)) in opened.iter().zip(wanted) {
            let place = with(*id, |c| c.saved_place.get()).flatten();
            assert_eq!(place.and_then(|place| place.position), Some((x, 50)));
            assert_eq!(place.and_then(|place| place.size), Some((900, 700)));
            let shown = with(*id, |c| c.window.upgrade())
                .flatten()
                .expect("its window");
            assert_eq!(shown.get_dual_pane(), dual, "{name}");
            assert_eq!(session.panes[LEFT].tabs, [tab(name)]);
            let focus = with(*id, |c| c.focus_after_show.get());
            assert_eq!(focus, Some(*id == active), "{name}");
        }
        assert_eq!(windows::start_front(), Some(active));
        // As the event loop starts, each goes where it was, on the screens there are now.
        let screen = Screen {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
            scale: 1.0,
        };
        windows::for_each(|c| c.place_window(&[screen]));
        let places: Vec<_> = ids
            .iter()
            .map(|id| with(*id, |c| c.window_kept.borrow().position()).flatten())
            .collect();
        assert_eq!(places, [Some((10, 50)), Some((400, 50)), None]);
        // The others show, in their order; the active one is left to show last.
        show_other_windows(active);
        let visible: Vec<bool> = ids
            .iter()
            .map(|id| {
                with(*id, |c| c.window.upgrade())
                    .flatten()
                    .is_some_and(|shown| shown.window().is_visible())
            })
            .collect();
        assert_eq!(visible, [true, false, true]);
        windows::clear();

        // Settings without a window open one, at the defaults, which has the keyboard anyway.
        let lone = ui_bridge::new_main_window().expect("the window");
        let (active, opened) = open_windows(&lone, &Settings::default(), &shared, None);
        assert_eq!(opened.len(), 1);
        assert_eq!(with(active, |c| c.focus_after_show.get()), Some(false));
        assert_eq!(windows::start_front(), None);
        windows::clear();
        drop((window, lone));
        assert!(jobs.close_down_with_grace(ENGINE_END, ENGINE_END));
    }

    #[test]
    fn the_pointer_that_leaves_with_the_button_up_leaves_no_hover_behind() {
        i_slint_backend_testing::init_no_event_loop();
        let window = ui_bridge::new_main_window().expect("the window");
        window
            .window()
            .set_size(slint::LogicalSize::new(1280.0, 800.0));
        window.show().expect("it shows");
        let dir = tempfile::tempdir().expect("a temporary folder");
        let jobs = engine_in(dir.path());
        let saver = Saver::new(dir.path().join("config"), true);
        let controller = Controller::new(&window, jobs.clone(), Settings::default(), saver);
        // A toast keeps its time while the pointer is over it: what Slint thinks is under the
        // pointer shows there.
        let text = "항목 1개를 복사했습니다";
        let shown = || {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, text).next()
        };
        window.invoke_show_toast(text.into(), "되돌리기".into(), 3);
        slint::platform::update_timers_and_animations();
        let toast = shown().expect("the toast shows");
        let (at, size) = (toast.absolute_position(), toast.size());
        let position = slint::LogicalPosition::new(at.x + 8.0, at.y + size.height / 2.0);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved { position });
        slint::platform::update_timers_and_animations();
        // With the button down (a drag that went out of the window), the pointer that left is
        // the drag's: nothing is told.
        controller.left_down.set(true);
        controller.pointer_left();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(20));
        assert!(shown().is_some(), "still under the pointer");
        // With it up, Slint hears that the pointer left (its adapter would not, while it thinks a
        // button is pressed): nothing stays under it, and the toast's time runs again.
        controller.left_down.set(false);
        controller.pointer_left();
        slint::platform::update_timers_and_animations();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(9));
        assert!(shown().is_none(), "no hover left behind");
        drop(controller);
        assert!(jobs.close_down_with_grace(ENGINE_END, ENGINE_END));
    }

    /// As the window comes to the front, the theme of the system's setting is picked again:
    /// for 시스템 설정 따르기 alone, never for a theme chosen in the 보기 menu.
    #[test]
    fn the_window_in_front_looks_at_the_system_s_theme_again_while_it_follows_it() {
        use crate::theme::Builtin;

        i_slint_backend_testing::init_no_event_loop();
        let window = ui_bridge::new_main_window().expect("the window");
        window.show().expect("it shows");
        let dir = tempfile::tempdir().expect("a temporary folder");
        let jobs = engine_in(dir.path());
        let saver = Saver::new(dir.path().join("config"), true);
        let settings = Settings {
            theme: ThemeChoice::Dark,
            ..Settings::default()
        };
        let controller = Controller::new(&window, jobs.clone(), settings, saver);
        ui_bridge::follow_theme(&window);
        window.set_theme_choice(theme_number(ThemeChoice::Dark));
        window.invoke_show_theme();
        assert_eq!(ui_bridge::shown_theme(&window), Builtin::Dark.tokens());
        // A theme of its own: the window keeps what it shows (here put there by hand).
        ui_bridge::show_theme(&window, &Builtin::Light.tokens());
        controller.look_at_system_theme();
        assert_eq!(ui_bridge::shown_theme(&window), Builtin::Light.tokens());
        // Following the system (the testing backend's is light): picked again, with the high
        // contrast setting as the system has it now.
        controller.choose_theme(ThemeChoice::System);
        slint::platform::update_timers_and_animations();
        ui_bridge::show_theme(&window, &Builtin::Dark.tokens());
        controller.look_at_system_theme();
        let system = crate::theme::builtin(
            ThemeChoice::System,
            false,
            rf_platform::desktop::high_contrast(),
        );
        assert_eq!(ui_bridge::shown_theme(&window), system);
        drop(controller);
        assert!(jobs.close_down_with_grace(ENGINE_END, ENGINE_END));
    }

    /// When the press that is armed began, by the press machine's own clock.
    fn pressed_at(c: &Controller) -> Instant {
        c.press.machine.borrow().since().expect("a press is armed")
    }

    /// The rename window that shows, by the name of the item it renames.
    fn renaming(c: &Controller) -> Option<String> {
        match c.state.borrow().as_ref()?.modal() {
            Some(Modal::Name(dialog)) if dialog.renames().is_some() => Some(dialog.initial.clone()),
            _ => None,
        }
    }

    #[test]
    fn a_slow_second_click_on_the_name_renames_once_its_wait_is_over() {
        let d = Dragging::new();
        let c = &d.controller;
        // x.txt is the only selection already (the keys chose it, say).
        if let Some(state) = c.state.borrow_mut().as_mut() {
            state.click_row(LEFT, 0, false, false);
        }
        c.redraw();
        // Every time below is given, as the window gives the times of its events: the test
        // reads no clock to time a press. The base lies an hour ahead of the real clock, so
        // that the controller's own timer of the wait, which runs on that clock, never comes
        // due while the test runs; the cases lie seconds apart, past the double-click time.
        let ms = Duration::from_millis;
        let base = Instant::now() + Duration::from_secs(3600);
        let case = |n: u32| base + Duration::from_secs(10) * n;
        let click = |at: Instant| {
            c.slow_press(LEFT, 0, false, true, at);
            c.slow_release(at + ms(80));
        };
        // A click on the name: the rename waits out the double-click time from its press.
        click(case(0));
        let due = c.slow_waits_until().expect("the rename waits");
        assert_eq!(due, case(0) + crate::state::DOUBLE_CLICK);
        c.slow_tick_at(due.checked_sub(ms(1)).expect("an instant"));
        assert_eq!(renaming(c), None);
        c.slow_tick_at(due);
        assert_eq!(renaming(c).as_deref(), Some("x.txt"));
        assert_eq!(c.slow_waits_until(), None);
        c.update(AppState::dialog_cancelled);
        // Held past the double-click time, it renames as it is let go.
        c.slow_press(LEFT, 0, false, true, case(1));
        c.slow_release(case(1) + ms(600));
        assert_eq!(renaming(c).as_deref(), Some("x.txt"));
        c.update(AppState::dialog_cancelled);

        // A second press within the time (a double click's): nothing waits, nothing opens.
        click(case(2));
        assert!(c.slow_waits_until().is_some());
        click(case(2) + ms(200));
        assert_eq!(c.slow_waits_until(), None);
        c.slow_tick_at(case(3));
        assert_eq!(renaming(c), None);
        // Off the name, or with Ctrl or Shift: nothing waits.
        c.slow_press(LEFT, 0, false, false, case(4));
        c.slow_release(case(4) + ms(80));
        c.slow_press(LEFT, 0, true, true, case(5));
        c.slow_release(case(5) + ms(80));
        assert_eq!(c.slow_waits_until(), None);
        // A row's activation (a double click), or a key (the hook cancels the press), in the
        // meantime: nothing opens either.
        click(case(6));
        d.window.invoke_row_activated(0, 99);
        assert_eq!(c.slow_waits_until(), None);
        click(case(7));
        c.press_cancel();
        assert_eq!(c.slow_waits_until(), None);
        c.slow_tick_at(case(8));
        assert_eq!(renaming(c), None);
    }

    #[test]
    fn a_long_press_opens_the_menu_where_it_was_pressed_and_the_release_ends_it() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        let ring = c.window.upgrade().expect("the window");
        let ring = ring.global::<crate::LongPressRing<'_>>();
        // The press, as the hook and Slint see it.
        d.move_to(d.row);
        d.left(true, d.row);
        c.pointer.set(Some(WindowPoint { x, y }));
        c.press_began(Spot::new(x, y), None);
        assert!(c.press.machine.borrow().is_armed());
        assert!(c.press.timer.running());
        // The times below count from the press itself: a clock read before it would be early
        // by however long the window took to answer, which on a cold start is longer than the
        // ring's delay.
        let start = pressed_at(c);
        // A click shows no ring; a press held a while does, filling.
        c.press_tick_at(start + Duration::from_millis(50));
        assert!(!ring.get_shown());
        c.press_tick_at(start + Duration::from_millis(300));
        assert!(ring.get_shown());
        assert!(ring.get_progress() > 0.0 && ring.get_progress() < 1.0);
        assert_eq!((ring.get_x(), ring.get_y()), (x, y));
        // At the time, the menu opens at the press; the ring and the timer are gone, and the
        // button counts as up for the window.
        c.press_tick_at(start + Duration::from_millis(900));
        assert!(!ring.get_shown());
        assert!(!c.press.timer.running());
        assert!(!c.left_down.get());
        let menu = d.window.global::<ItemMenu<'_>>();
        assert_eq!((menu.get_at_x(), menu.get_at_y()), (x, y));
        // It is the item menu, in the menu the app draws.
        assert_eq!(
            shown_menu(&d),
            Some(ui_bridge::word(&d.window, "item-menu-name"))
        );
        // The pressed row is the item the menu is of.
        let selected = c
            .state
            .borrow()
            .as_ref()
            .map(|state| state.panes()[LEFT].active_tab().selection().len());
        assert_eq!(selected, Some(1));
        // The release that follows ends the press and nothing else, and only once.
        assert!(c.press_released());
        assert!(!c.release_swallowed());
        assert!(!c.press_released());
    }

    #[test]
    fn a_press_elsewhere_completes_after_a_long_press_whose_release_never_came() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        d.move_to(d.row);
        d.left(true, d.row);
        c.pointer.set(Some(WindowPoint { x, y }));
        c.press_began(Spot::new(x, y), None);
        let start = pressed_at(c);
        c.press_tick_at(start + Duration::from_secs(2));
        assert!(!c.press.machine.borrow().is_armed());
        // The OS menu's loop took the release. The next press is on the toolbar, which arms
        // nothing, and its release must reach Slint.
        c.press_began(Spot::new(x, 4.0), None);
        assert!(
            !c.press_released(),
            "the release of the toolbar press goes on"
        );
        // A menu that opened and then lost the window's focus likewise forgets the press.
        c.press_began(Spot::new(x, y), None);
        c.press_tick_at(Instant::now() + Duration::from_secs(2));
        c.fingers_changed(true);
        c.press_focus_lost();
        assert_eq!(c.fingers_changed(true), 1, "the fingers count afresh");
        assert!(!c.press_released());
    }

    #[test]
    fn the_release_of_a_long_press_ticks_no_checkbox() {
        let d = Dragging::new();
        let c = &d.controller;
        let selected = || {
            c.state
                .borrow()
                .as_ref()
                .map(|state| state.panes()[LEFT].active_tab().selection().len())
        };
        assert_eq!(selected(), Some(0));
        // The synthetic release of a long press that opened a menu is swallowed.
        c.press.swallow.set(true);
        d.window.invoke_row_checkbox(0, 0);
        c.press.swallow.set(false);
        assert_eq!(selected(), Some(0), "the selection is left as it was");
        // A click on the checkbox otherwise ticks the row.
        d.window.invoke_row_checkbox(0, 0);
        assert_eq!(selected(), Some(1));
    }

    #[test]
    fn a_long_press_on_the_part_without_rows_opens_the_folders_menu() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y + 200.0);
        let found = d.window.invoke_press_at(x, y);
        assert!(found.found && found.index == -1, "{found:?}");
        c.pointer.set(Some(WindowPoint { x, y }));
        c.left_down.set(true);
        c.press_began(Spot::new(x, y), None);
        assert!(c.press.machine.borrow().is_armed());
        let start = pressed_at(c);
        c.press_tick_at(start + Duration::from_secs(2));
        let menu = d.window.global::<ItemMenu<'_>>();
        assert_eq!((menu.get_at_x(), menu.get_at_y()), (x, y));
        assert!(!c.left_down.get());
        assert_eq!(
            shown_menu(&d),
            Some(ui_bridge::word(&d.window, "folder-menu-name"))
        );
        // Nothing was selected by a press on no row.
        let selected = c
            .state
            .borrow()
            .as_ref()
            .map(|state| state.panes()[LEFT].active_tab().selection().len());
        assert_eq!(selected, Some(0));
    }

    /// The name, for the screen readers, of the menu the app draws that shows (its first panel's);
    /// `None` while none does.
    fn shown_menu(d: &Dragging) -> Option<String> {
        slint::platform::update_timers_and_animations();
        if !d.window.get_app_menu_shows() {
            return None;
        }
        slint::Model::row_data(&d.window.get_app_menu_levels(), 0)
            .map(|level| level.title.to_string())
    }

    /// The text and the modifiers of the chords that open the menu of the items here
    /// (`Command::ContextMenu`): the menu key on Windows and Linux, Linux's Shift+F10, macOS ⌃↩.
    fn context_menu_keys() -> Vec<(String, Mods)> {
        keys_of(&Command::ContextMenu)
    }

    /// The text and the modifiers of the chords of `command` on this system (`keys.rs`).
    fn keys_of(command: &Command) -> Vec<(String, Mods)> {
        keys::bindings(Os::CURRENT)
            .filter(|(_, bound)| *bound == command)
            .map(|(chord, _)| {
                let text = match chord.press {
                    keys::Press::Key(key) => char::from(key).to_string(),
                    keys::Press::Char(c) => c.to_string(),
                };
                (text, chord.mods)
            })
            .collect()
    }

    #[test]
    fn the_item_menu_opens_in_the_menu_the_app_draws_at_a_right_press_and_from_its_keys() {
        use slint::platform::{Key, PointerEventButton, WindowEvent};

        let d = Dragging::new();
        let c = &d.controller;
        let item_menu = ui_bridge::word(&d.window, "item-menu-name");
        let close = || {
            d.window.invoke_app_menu_dismissed();
            assert_eq!(shown_menu(&d), None);
        };
        // A right press on the row of x.txt, as Slint sees it (no menu of Windows' own first):
        // the row is chosen, then its menu shows where the press was.
        let button = PointerEventButton::Right;
        d.move_to(d.row);
        d.window
            .window()
            .dispatch_event(WindowEvent::PointerPressed {
                position: d.row,
                button,
            });
        d.window
            .window()
            .dispatch_event(WindowEvent::PointerReleased {
                position: d.row,
                button,
            });
        assert_eq!(shown_menu(&d), Some(item_menu.clone()));
        assert_eq!(left_selected(c), Some(1), "the row is chosen first");
        let menu = d.window.global::<ItemMenu<'_>>();
        assert_eq!((menu.get_at_x(), menu.get_at_y()), (d.row.x, d.row.y));
        close();
        // Each key of the menu here opens it by the chosen row, where the keys open it.
        let keys = context_menu_keys();
        let menu_key = char::from(Key::Menu).to_string();
        let shift_f10 = (
            char::from(Key::F10).to_string(),
            Mods {
                shift: true,
                ..Mods::NONE
            },
        );
        match Os::CURRENT {
            Os::Windows => assert_eq!(keys, [(menu_key, Mods::NONE)]),
            Os::Other => {
                assert!(keys.contains(&(menu_key, Mods::NONE)), "{keys:?}");
                assert!(keys.contains(&shift_f10), "{keys:?}");
            }
            // ⌃↩: Slint reports Control as `meta` on macOS (and Command as `ctrl`), as the
            // table's `CTL` says (keys.rs, private to it).
            Os::MacOs => assert_eq!(
                keys,
                [(
                    char::from(Key::Return).to_string(),
                    Mods {
                        meta: true,
                        ..Mods::NONE
                    }
                )]
            ),
        }
        let place = d.window.invoke_item_menu_place(0, 0);
        for (text, mods) in keys {
            assert!(c.key(&text, mods, false), "{text:?} {mods:?}");
            assert_eq!(shown_menu(&d), Some(item_menu.clone()), "{text:?} {mods:?}");
            assert_eq!((menu.get_at_x(), menu.get_at_y()), (place.x, place.y));
            close();
        }
        d.end();
    }

    #[test]
    fn a_drop_whose_menu_closes_with_no_choice_leaves_the_files_where_they_were() {
        use slint::platform::WindowEvent;

        let d = Dragging::new();
        let c = &d.controller;
        // The drop asks with a menu (매번 묻기).
        if let Some(state) = c.state.borrow_mut().as_mut() {
            state.set_drag_default(settings::DragDefault::Ask);
        }
        let outside = tempfile::tempdir().expect("a temporary folder");
        let file = outside.path().join("dropped.txt");
        std::fs::write(&file, b"d").expect("a file");
        let into = d.dir.path().join("left").join("dropped.txt");
        let drop_menu = ui_bridge::word(&d.window, "drop-menu-name");
        // A turn takes the files of the drop, the next one does what the drop asks.
        let turns = || {
            for _ in 0..2 {
                slint::platform::update_timers_and_animations();
            }
        };
        let escape: SharedString = char::from(slint::platform::Key::Escape).to_string().into();
        // What the menu tells the window it chose, which goes on to Rust as the controller has it.
        let said = Rc::new(RefCell::new(Vec::<String>::new()));
        let record = Rc::clone(&said);
        let id = d.controller.id();
        d.window.on_drop_menu_chosen(move |name| {
            record.borrow_mut().push(name.to_string());
            drop_menu_chosen(&name, id);
        });
        for close in [
            "Esc",
            "a press beside it",
            "the window's loss of focus",
            "another menu in its place",
        ] {
            c.file_dropped(file.clone());
            turns();
            assert_eq!(shown_menu(&d), Some(drop_menu.clone()), "{close}");
            if close == "Esc" {
                d.window.window().dispatch_event(WindowEvent::KeyPressed {
                    text: escape.clone(),
                });
                d.window.window().dispatch_event(WindowEvent::KeyReleased {
                    text: escape.clone(),
                });
            } else if close == "the window's loss of focus" {
                d.window
                    .window()
                    .dispatch_event(WindowEvent::WindowActiveChanged(false));
                turns();
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(1));
                turns();
                d.window
                    .window()
                    .dispatch_event(WindowEvent::WindowActiveChanged(true));
            } else if close == "another menu in its place" {
                // The 보기 menu, from its key: the drop's menu goes, and the 보기 menu shows.
                d.window.invoke_show_view_menu();
                turns();
                assert_eq!(
                    shown_menu(&d),
                    Some(ui_bridge::word(&d.window, "toolbar-view")),
                    "{close}"
                );
                d.window.invoke_close_app_menu();
            } else {
                // Beside its panel, on the right pane's list.
                let beside = i_slint_backend_testing::ElementHandle::find_by_element_type_name(
                    &d.window,
                    "MenuFrame",
                )
                .filter(|panel| panel.size().height > 0.0)
                .all(|panel| {
                    let (at, size) = (panel.absolute_position(), panel.size());
                    d.there.x < at.x
                        || d.there.x > at.x + size.width
                        || d.there.y < at.y
                        || d.there.y > at.y + size.height
                });
                assert!(beside, "the press is beside the menu");
                d.left(true, d.there);
                d.left(false, d.there);
            }
            turns();
            assert_eq!(shown_menu(&d), None, "{close}");
            // The menu said 취소 once, as it closed.
            assert_eq!(
                said.borrow_mut().drain(..).collect::<Vec<_>>(),
                ["cancel"],
                "{close}"
            );
            // The drop was answered as 취소: a choice now makes nothing.
            let later = c
                .state
                .borrow_mut()
                .as_mut()
                .map(|state| state.drop_menu_chosen(Some(TransferMode::Copy)).len());
            assert_eq!(later, Some(0), "{close}");
            turns();
            assert!(file.exists(), "{close}");
            assert!(!into.exists(), "{close}");
        }
        d.end();
    }

    /// The apps that can open a file come a while after the item menu closed: a menu that shows
    /// by then stays, and the apps' never shows; with none showing, theirs does.
    #[test]
    fn the_apps_that_come_late_leave_the_menu_that_shows() {
        let d = Dragging::new();
        let c = &d.controller;
        let view = ui_bridge::word(&d.window, "toolbar-view");
        d.window.invoke_show_view_menu();
        assert_eq!(shown_menu(&d), Some(view.clone()));
        c.show_menu(MenuShown::Apps(vec!["Writer".to_owned()]));
        assert_eq!(shown_menu(&d), Some(view));
        d.window.invoke_close_app_menu();
        assert_eq!(shown_menu(&d), None);
        c.show_menu(MenuShown::Apps(vec!["Writer".to_owned()]));
        assert_eq!(
            shown_menu(&d),
            Some(ui_bridge::word(&d.window, "command-open-with"))
        );
        d.window.invoke_close_app_menu();
        d.end();
    }

    /// The keys open the menus of the sidebar the app draws: a favorite's and the empty part's,
    /// in the tree that has the keys, by their names for the screen readers.
    #[test]
    fn the_keys_open_the_sidebar_s_menus() {
        let d = Dragging::new();
        let c = &d.controller;
        // 즐겨찾기 one, then the collection 여행, then the label of an item, then 휴지통.
        let [_, bin] = places::shell_places();
        c.set_places(&[
            Place {
                label: "one".to_owned(),
                path: VPath::local(d.dir.path().join("left")).expect("a local path"),
                kind: places::PlaceKind::Kept,
                space: None,
                ejects: None,
            },
            bin,
        ]);
        let mut all = Collections::default();
        all.create("여행").expect("a name");
        c.update(|state| state.set_collections(Arc::new(all), None));
        let mut worn = Stickers::default();
        worn.change(&items("a", &["x"]), &give(Label::Red));
        c.update(|state| state.set_stickers(Arc::new(worn)));
        slint::platform::update_timers_and_animations();
        for (menu, name) in [
            (MenuShown::Favorite { index: 0 }, "favorite-menu-name"),
            (MenuShown::Collection { row: 1 }, "collection-menu-name"),
            (MenuShown::Worn { row: 2 }, "worn-menu-name"),
            (MenuShown::Trash { row: 3 }, "trash-menu-name"),
            (MenuShown::FavoritesBlank, "sidebar-menu-name"),
        ] {
            c.show_menu(menu);
            assert_eq!(shown_menu(&d), Some(ui_bridge::word(&d.window, name)));
            d.window.invoke_close_app_menu();
            assert_eq!(shown_menu(&d), None);
        }
        d.end();
    }

    /// The tree's menu key opens a favorite's menu with the moves its row allows, as a right
    /// press on it does: 위로 off on the first favorite, 아래로 off on the last (the menu Slint
    /// opened from the keys had both on).
    #[test]
    fn the_tree_s_menu_key_opens_a_favorite_s_menu_with_the_moves_its_row_allows() {
        use slint::platform::Key;

        let d = Dragging::new();
        let c = &d.controller;
        let kept = |label: &str, folder: &str| Place {
            label: label.to_owned(),
            path: VPath::local(d.dir.path().join(folder)).expect("a local path"),
            kind: places::PlaceKind::Kept,
            space: None,
            ejects: None,
        };
        c.set_places(&[kept("one", "left"), kept("two", "right")]);
        slint::platform::update_timers_and_animations();
        let word = |key: &str| ui_bridge::word(&d.window, key);
        let (up, down) = (word("sidebar-move-up"), word("sidebar-move-down"));
        // Whether the items 위로 and 아래로 of the menu that shows can be chosen.
        let moves = || {
            let level =
                slint::Model::row_data(&d.window.get_app_menu_levels(), 0).expect("the menu shows");
            let enabled = |title: &str| {
                slint::Model::iter(&level.rows)
                    .find(|row| row.title == title)
                    .map(|row| row.enabled)
            };
            (enabled(&up), enabled(&down))
        };
        let (menu, menu_mods) = context_menu_keys().remove(0);
        // The tree takes the keys (F6), its cursor on the left pane's folder: the first favorite.
        let (to_tree, to_tree_mods) = keys_of(&Command::FocusTree).remove(0);
        assert!(c.key(&to_tree, to_tree_mods, false));
        assert!(c.tree_key(LEFT, &menu, menu_mods));
        assert_eq!(shown_menu(&d), Some(word("favorite-menu-name")));
        assert_eq!(moves(), (Some(false), Some(true)), "the first favorite");
        d.window.invoke_close_app_menu();
        // ↓ to the second favorite, the last.
        let below = char::from(Key::DownArrow).to_string();
        assert!(c.tree_key(LEFT, &below, Mods::NONE));
        assert!(c.tree_key(LEFT, &menu, menu_mods));
        assert_eq!(shown_menu(&d), Some(word("favorite-menu-name")));
        assert_eq!(moves(), (Some(true), Some(false)), "the last favorite");
        d.window.invoke_close_app_menu();
        d.end();
    }

    /// Opens the 보기 menu, which the app draws over the whole window (THEME-07), as its key
    /// does: the places the winit hooks look for under the pointer are none while it shows.
    fn view_menu_opens(d: &Dragging) {
        d.window.invoke_show_view_menu();
        slint::platform::update_timers_and_animations();
        assert!(d.window.get_app_menu_shows());
        assert!(d.window.invoke_drops_blocked());
        assert!(!d.window.invoke_spot_at(d.row.x, d.row.y).found);
        assert!(!d.window.invoke_press_at(d.row.x, d.row.y).found);
    }

    /// The rows selected in the left pane.
    fn left_selected(c: &Controller) -> Option<usize> {
        c.state
            .borrow()
            .as_ref()
            .map(|state| state.panes()[LEFT].active_tab().selection().len())
    }

    #[test]
    fn a_press_beside_the_menu_the_app_draws_arms_no_long_press_and_only_closes_it() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        view_menu_opens(&d);
        // The press on the row of x.txt as the hook sees it, then as Slint does: no long press is
        // armed, and the press closes the menu and goes no further.
        c.pointer.set(Some(WindowPoint { x, y }));
        assert!(!winit_mouse_button(
            ElementState::Pressed,
            MouseButton::Left,
            c.id()
        ));
        assert!(!c.press.machine.borrow().is_armed());
        assert!(!c.press.timer.running());
        d.left(true, d.row);
        assert!(!d.window.get_app_menu_shows(), "the press closed the menu");
        assert!(!c.press_released());
        d.left(false, d.row);
        assert_eq!(left_selected(c), Some(0), "the press selected nothing");
        c.press_tick_at(Instant::now() + Duration::from_secs(2));
        let menu = d.window.global::<ItemMenu<'_>>();
        assert_ne!((menu.get_at_x(), menu.get_at_y()), (x, y), "no menu opened");

        // Closed, the same press arms a long press, as it always did.
        assert!(!winit_mouse_button(
            ElementState::Pressed,
            MouseButton::Left,
            c.id()
        ));
        assert!(c.press.machine.borrow().is_armed());
        c.press_cancel();
        c.left_down.set(false);
        d.end();
    }

    #[test]
    fn a_right_press_beside_the_menu_the_app_draws_shows_no_menu_of_windows_and_only_closes_it() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        // Windows' own menu shows in the place of the app's at a right press (OPS-05).
        if let Some(state) = c.state.borrow_mut().as_mut() {
            state.offer_system_menu(true);
            state.set_system_menu_first(true);
        }
        view_menu_opens(&d);
        c.pointer.set(Some(WindowPoint { x, y }));
        // The hook finds no row under the menu (`right_pressed` asks `spot-at`), so neither
        // Windows' menu shows nor is the press kept from Slint, which closes the menu with it.
        assert!(!winit_mouse_button(
            ElementState::Pressed,
            MouseButton::Right,
            c.id()
        ));
        let menu = d.window.global::<ItemMenu<'_>>();
        assert_ne!(
            (menu.get_at_x(), menu.get_at_y()),
            (x, y),
            "no menu's place"
        );
        assert!(d.window.get_app_menu_shows());
        let button = slint::platform::PointerEventButton::Right;
        for event in [
            slint::platform::WindowEvent::PointerPressed {
                position: d.row,
                button,
            },
            slint::platform::WindowEvent::PointerReleased {
                position: d.row,
                button,
            },
        ] {
            d.window.window().dispatch_event(event);
        }
        slint::platform::update_timers_and_animations();
        assert!(!d.window.get_app_menu_shows(), "the press closed the menu");
        assert_eq!(left_selected(c), Some(0), "the press selected nothing");
        assert!(!d.window.invoke_drops_blocked(), "no menu of the row shows");

        // Closed, the right press finds the row again, where Windows' own menu shows as it always
        // did (not here: the system's menu waits for a person).
        let found = d.window.invoke_spot_at(x, y);
        assert!(found.found && found.place == DropPlace::List && found.side == 0);
        assert_eq!(found.index, 0);
        d.end();
    }

    #[test]
    fn the_mouse_s_back_closes_the_menu_the_app_draws_and_goes_nowhere() {
        use i_slint_backend_testing::{AccessibleRole, ElementHandle};

        let d = Dragging::new();
        let c = &d.controller;
        let location = |side: usize| {
            c.state
                .borrow()
                .as_ref()
                .map(|state| state.panes()[side].active_tab().location().clone())
                .expect("the state")
        };
        let (first, second) = (location(LEFT), location(RIGHT));
        c.update(|state| state.go_to(second.clone()));
        assert_eq!(location(LEFT), second);
        // The middle of 뒤로, whose long press lists the folders behind (NAV-04).
        let back = d.window.global::<crate::Tr<'_>>().get_toolbar_back();
        let back = ElementHandle::find_by_accessible_label(&d.window, &back)
            .find(|found| found.accessible_role() == Some(AccessibleRole::Button))
            .expect("the button 뒤로");
        let (at, size) = (back.absolute_position(), back.size());
        let (bx, by) = (at.x + size.width / 2.0, at.y + size.height / 2.0);
        assert_eq!(d.window.invoke_visits_button_at(bx, by), 0);

        view_menu_opens(&d);
        assert_eq!(
            d.window.invoke_visits_button_at(bx, by),
            -1,
            "no long press of 뒤로"
        );
        // Slint never sees the fourth button: the hook closes the menu, and the pane stays.
        assert!(winit_mouse_button(
            ElementState::Pressed,
            MouseButton::Back,
            c.id()
        ));
        assert!(winit_mouse_button(
            ElementState::Released,
            MouseButton::Back,
            c.id()
        ));
        slint::platform::update_timers_and_animations();
        assert!(!d.window.get_app_menu_shows(), "the press closed the menu");
        assert_eq!(location(LEFT), second, "and went nowhere");

        // Closed, the fourth button goes back, as it always did, and 뒤로 has its long press.
        assert_eq!(d.window.invoke_visits_button_at(bx, by), 0);
        assert!(winit_mouse_button(
            ElementState::Pressed,
            MouseButton::Back,
            c.id()
        ));
        assert_eq!(location(LEFT), first);
        d.end();
    }

    #[test]
    fn ctrl_and_the_wheel_or_a_pinch_over_the_menu_the_app_draws_size_no_icons() {
        let d = Dragging::new();
        let c = &d.controller;
        let mode = || {
            c.state
                .borrow()
                .as_ref()
                .map(|state| state.panes()[LEFT].active_tab().view().mode)
        };
        let before = mode();
        c.pointer.set(Some(WindowPoint {
            x: d.row.x,
            y: d.row.y,
        }));
        c.zoom_key(true);
        view_menu_opens(&d);
        // The hook finds no list under the pointer: the wheel goes on to Slint, where the menu
        // takes it; nor does a pinch size the active pane's icons behind the menu.
        assert!(!c.zoom_wheel(Some(1.0), 0.0));
        c.zoom_pinch(1.0, true);
        assert_eq!(mode(), before);
        assert!(d.window.get_app_menu_shows(), "the wheel is no press");

        // Closed, Ctrl and the wheel size the icons, as they always did.
        d.window.invoke_app_menu_dismissed();
        slint::platform::update_timers_and_animations();
        assert!(!d.window.get_app_menu_shows());
        assert!(c.zoom_wheel(Some(1.0), 0.0));
        assert_ne!(mode(), before);
        c.zoom_key(false);
        d.end();
    }

    #[test]
    fn files_dropped_while_the_menu_the_app_draws_shows_are_not_taken() {
        let d = Dragging::new();
        let c = &d.controller;
        // The drop asks with a menu (매번 묻기): that menu is the sign of a drop taken.
        if let Some(state) = c.state.borrow_mut().as_mut() {
            state.set_drag_default(settings::DragDefault::Ask);
        }
        let outside = tempfile::tempdir().expect("a temporary folder");
        let file = outside.path().join("dropped.txt");
        std::fs::write(&file, b"d").expect("a file");
        // A turn takes the files of the drop, the next one does what the drop asks.
        let turns = || {
            for _ in 0..2 {
                slint::platform::update_timers_and_animations();
            }
        };
        view_menu_opens(&d);
        c.file_dropped(file.clone());
        turns();
        assert!(d.window.get_app_menu_shows(), "a drop is no press");
        d.window.invoke_app_menu_dismissed();
        slint::platform::update_timers_and_animations();
        assert!(!d.window.invoke_drops_blocked(), "the drop asked nothing");
        assert!(c.dropped_files.borrow().is_empty());

        // Closed, the drop asks, as it always did.
        c.file_dropped(file);
        turns();
        assert!(
            d.window.invoke_drops_blocked(),
            "the menu of 놓을 때 묻기 shows"
        );
        d.end();
    }

    #[test]
    fn a_press_that_moves_past_the_threshold_or_ends_early_opens_no_menu() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        let start = Instant::now();
        let untouched = |c: &Controller| {
            let menu = c
                .window
                .upgrade()
                .expect("the window")
                .global::<ItemMenu<'_>>()
                .get_at_x();
            menu == 0.0
        };
        // Moved 9 px: a drag (or a scroll), cancelled before its time.
        c.press_began(Spot::new(x, y), None);
        c.press_moved(Spot::new(x + 3.0, y + 2.0));
        assert!(c.press.machine.borrow().is_armed(), "a wobble stays armed");
        c.press_moved(Spot::new(x + 9.0, y));
        assert!(!c.press.machine.borrow().is_armed());
        assert!(!c.press.timer.running());
        c.press_tick_at(start + Duration::from_secs(5));
        assert!(untouched(c));
        assert!(!c.press_released(), "its release is the drag's");
        // Released before its time: a click.
        c.press_began(Spot::new(x, y), None);
        assert!(!c.press_released());
        assert!(!c.press.timer.running());
        c.press_tick_at(start + Duration::from_secs(5));
        assert!(untouched(c));
        // A second button, a key, or the pointer leaving cancels it.
        c.press_began(Spot::new(x, y), None);
        c.press_cancel();
        assert!(!c.press.machine.borrow().is_armed());
        assert!(!c.press.timer.running());
        c.press_tick_at(start + Duration::from_secs(5));
        assert!(untouched(c));
    }

    #[test]
    fn a_press_arms_only_on_a_list_and_only_when_the_setting_is_on() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        let armed = |c: &Controller| c.press.machine.borrow().is_armed();
        c.press_began(Spot::new(x, y), None);
        assert!(armed(c));
        c.press_cancel();
        // The tab strip, the toolbar and the sidebar are no place to hold a press.
        for (px, py) in [(x, 4.0), (x, 40.0), (20.0, y)] {
            c.press_began(Spot::new(px, py), None);
            assert!(!armed(c), "{px} {py}");
            assert!(!c.press.timer.running());
        }
        // While a dialog shows over the panes.
        d.window.set_dialog(DialogKind::Message);
        c.press_began(Spot::new(x, y), None);
        assert!(!armed(c));
        d.window.set_dialog(DialogKind::None);
        // With the setting off.
        c.update(|state| {
            state.set_long_press(false);
            Vec::new()
        });
        c.press_began(Spot::new(x, y), None);
        assert!(!armed(c));
        c.update(|state| {
            state.set_long_press(true);
            Vec::new()
        });
        c.press_began(Spot::new(x, y), None);
        assert!(armed(c));
        // The time of the setting is the press's.
        c.press_cancel();
        c.update(|state| {
            state.set_long_press_ms(1_200);
            Vec::new()
        });
        c.press_began(Spot::new(x, y), None);
        assert_eq!(
            c.press.machine.borrow().delay(),
            Duration::from_millis(1_200)
        );
        c.press_cancel();
    }

    #[test]
    fn a_second_finger_cancels_the_press_of_the_first() {
        let d = Dragging::new();
        let c = &d.controller;
        let (x, y) = (d.row.x, d.row.y);
        assert_eq!(c.fingers_changed(true), 1);
        c.press_began(Spot::new(x, y), Some(7));
        assert!(c.is_press_finger(7));
        assert!(!c.is_press_finger(8));
        assert_eq!(c.fingers_changed(true), 2);
        c.press_cancel();
        assert!(!c.press.machine.borrow().is_armed());
        assert_eq!(c.fingers_changed(false), 1);
        assert_eq!(c.fingers_changed(false), 0);
        assert_eq!(c.fingers_changed(false), 0, "never below none");
    }

    #[test]
    fn a_drop_refused_while_the_state_is_borrowed_ends_what_the_drag_showed() {
        use rf_platform::dnd::DroppedItems;

        use crate::{DropAt, DropPlace};

        i_slint_backend_testing::init_no_event_loop();
        let window = ui_bridge::new_main_window().expect("the window");
        window.show().expect("it shows");
        let dir = tempfile::tempdir().expect("a temporary folder");
        let jobs = engine_in(dir.path());
        let saver = Saver::new(dir.path().join("config"), true);
        let controller = Controller::new(&window, jobs.clone(), Settings::default(), saver);
        // What the last hover of a drag of another app left: the place it took, the list that
        // scrolls under it, what the system shows under its pointer, the time of a rest.
        let place = DropAt {
            found: true,
            place: DropPlace::List,
            side: 0,
            index: -1,
        };
        window.set_outside_over(place.clone());
        window.set_outside_drop(place);
        window.set_outside_here(true);
        controller.outside_hint.borrow_mut().message = "이동 → %1".to_owned();
        let folder = VPath::local(dir.path()).expect("a local path");
        controller
            .spring
            .hover(Some((DropSpot::Pane { side: 0, row: None }, folder)));
        assert!(controller.spring.running());

        // The system drops while the state is borrowed (a loop of its own inside the app's
        // code): nothing is done, and nothing of the drag shows or runs on.
        let held = controller.state.borrow_mut();
        let items = DroppedItems {
            paths: vec![dir.path().join("a.txt")],
            ..DroppedItems::default()
        };
        let at = WindowPoint { x: 400.0, y: 300.0 };
        let done = controller.outside_drop(at, items, DragMods::default(), Effects::COPY, false);
        drop(held);
        assert_eq!(done, None);
        assert!(!window.get_outside_over().found);
        assert!(!window.get_outside_drop().found);
        assert!(!window.get_outside_here());
        assert_eq!(controller.outside_hint(), DropHint::default());
        assert!(!controller.spring.running());
        drop(controller);
        assert!(jobs.close_down_with_grace(ENGINE_END, ENGINE_END));
    }

    /// A window with the app's controller, as [`begin`] connects them, whose left pane lists the
    /// file `x.txt` of a folder and whose right pane an empty folder, both real; the drops Slint
    /// makes are counted. What the winit hook would do is done by hand: the tests have no winit.
    struct Dragging {
        window: MainWindow,
        controller: Rc<Controller>,
        jobs: Jobs,
        /// How many drops Slint made (`drop-items`).
        drops: Rc<Cell<usize>>,
        /// The middle of the row of `x.txt`, and a place of the right pane's list.
        row: slint::LogicalPosition,
        there: slint::LogicalPosition,
        /// The temporary folder that holds `left` and `right`.
        dir: tempfile::TempDir,
    }

    impl Dragging {
        fn new() -> Dragging {
            Dragging::of("x.txt")
        }

        /// The same with a file `name`.
        fn of(name: &str) -> Dragging {
            use i_slint_backend_testing::{AccessibleRole, ElementHandle};
            use rf_core::{Entry, EntryKind};

            i_slint_backend_testing::init_no_event_loop();
            let window = ui_bridge::new_main_window().expect("the window");
            window
                .window()
                .set_size(slint::LogicalSize::new(1280.0, 800.0));
            window.show().expect("it shows");
            let dir = tempfile::tempdir().expect("a temporary folder");
            let (left, right) = (dir.path().join("left"), dir.path().join("right"));
            std::fs::create_dir(&left).expect("a folder");
            std::fs::create_dir(&right).expect("a folder");
            std::fs::write(left.join(name), b"x").expect("a file");
            let jobs = engine_in(dir.path());
            let saver = Saver::new(dir.path().join("config"), true);
            let controller = Rc::new(Controller::new(
                &window,
                jobs.clone(),
                Settings::default(),
                saver,
            ));
            let id = controller.id();
            windows::insert(id, Some(&window), Rc::clone(&controller));
            connect(&window, id);
            testkit::leave_the_clipboard(&window);
            let drops = Rc::new(Cell::new(0));
            let counted = Rc::clone(&drops);
            window.on_drop_items(move |data, place, s, i| {
                counted.set(counted.get() + 1);
                with(id, |c| c.drop_items(&data, place, s, i)).unwrap_or(DragAction::None)
            });
            let left = VPath::local(&left).expect("a local path");
            let (mut state, effects) = AppState::new(
                left.clone(),
                VPath::local(&right).expect("a local path"),
                None,
            );
            for effect in effects {
                if let Effect::Load(request) = effect {
                    let entries = if request.path == left {
                        vec![Entry::new(name, EntryKind::File)]
                    } else {
                        Vec::new()
                    };
                    state.loaded(LoadEvent::Listed {
                        generation: request.generation,
                        entries,
                    });
                }
            }
            *controller.state.borrow_mut() = Some(state);
            controller.redraw();
            slint::platform::update_timers_and_animations();
            let row = ElementHandle::find_by_accessible_label(&window, name)
                .find(|found| found.accessible_role() == Some(AccessibleRole::ListItem))
                .expect("its row");
            let (at, size) = (row.absolute_position(), row.size());
            let row =
                slint::LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
            let there = slint::LogicalPosition::new(row.x + 640.0, row.y + 100.0);
            let spot = window.invoke_spot_at(there.x, there.y);
            assert!(spot.found && spot.place == DropPlace::List && spot.side == 1);
            Dragging {
                window,
                controller,
                jobs,
                drops,
                row,
                there,
                dir,
            }
        }

        /// The left button at `at`, pressed (`down`) or let go, as winit tells it to the hook
        /// and then to Slint.
        fn left(&self, down: bool, at: slint::LogicalPosition) {
            use slint::platform::{PointerEventButton, WindowEvent};

            let button = PointerEventButton::Left;
            self.controller.left_down.set(down);
            self.window.window().dispatch_event(if down {
                WindowEvent::PointerPressed {
                    position: at,
                    button,
                }
            } else {
                WindowEvent::PointerReleased {
                    position: at,
                    button,
                }
            });
            if !down {
                self.controller.left_button_released();
            }
            slint::platform::update_timers_and_animations();
        }

        fn move_to(&self, at: slint::LogicalPosition) {
            self.window
                .window()
                .dispatch_event(slint::platform::WindowEvent::PointerMoved { position: at });
            slint::platform::update_timers_and_animations();
        }

        /// A drag of the row of `x.txt` (its press selects it) over the right pane's list, which
        /// takes it.
        fn drag_row(&self) {
            self.move_to(self.row);
            self.left(true, self.row);
            for step in [10.0, 20.0, 30.0] {
                self.move_to(slint::LogicalPosition::new(self.row.x + step, self.row.y));
            }
            self.move_to(self.there);
            assert!(self.rows(), "a drag of rows is under way");
            assert!(self.over());
        }

        /// `DragPointer.rows`, as at the top of a turn of the event loop.
        fn rows(&self) -> bool {
            slint::platform::update_timers_and_animations();
            self.window.global::<DragPointer<'_>>().get_rows()
        }

        fn over(&self) -> bool {
            self.window.global::<DragPointer<'_>>().get_over()
        }

        /// Whether the drag the press readied is still the window's, never gone out of it
        /// (`AppState::drag_leaves_window` would hand it out now).
        fn never_went_out(&self) -> bool {
            self.controller
                .state
                .borrow_mut()
                .as_mut()
                .is_some_and(|state| state.drag_leaves_window().is_some())
        }

        fn end(self) {
            windows::clear();
            drop(self.controller);
            assert!(self.jobs.close_down_with_grace(ENGINE_END, ENGINE_END));
        }
    }

    /// The job `id`, a copy of `x.txt` into the right pane's folder, as the state follows it
    /// once the engine has announced it: the file it copies, and what it was asked.
    fn follow_copy(d: &Dragging, id: u64) -> (VPath, rf_jobs::JobSpec) {
        use rf_jobs::{JobId, JobSpec, JobState, TransferOptions, TransferSpec};

        let (from, to) = d
            .controller
            .state
            .borrow()
            .as_ref()
            .map(|state| {
                let from = state.panes()[LEFT].active_tab().location().clone();
                let to = state.panes()[RIGHT].active_tab().location().clone();
                (from, to)
            })
            .expect("the state");
        let source = from.join("x.txt").expect("a name");
        let spec = JobSpec::Transfer(
            TransferSpec::into_dir(
                TransferMode::Copy,
                std::slice::from_ref(&source),
                &to,
                TransferOptions::default(),
            )
            .expect("a transfer"),
        );
        d.controller.update(|state| {
            state.track(Started {
                id: JobId(id),
                work: words::JobWork::of(&spec),
                spec: Some(Arc::new(spec.clone())),
                origin: None,
                via_history: false,
            });
            Vec::new()
        });
        d.controller.job_event(JobEvent::State {
            id: JobId(id),
            state: JobState::Queued,
        });
        (source, spec)
    }

    /// Two copies of `x.txt`: job 1 runs and names its file, job 2 waits behind it. What job 2
    /// was asked.
    fn one_copy_runs_and_one_waits(d: &Dragging) -> rf_jobs::JobSpec {
        use rf_jobs::{JobId, JobState, Progress, Totals};

        let c = &d.controller;
        let (source, _) = follow_copy(d, 1);
        let (_, second) = follow_copy(d, 2);
        c.job_event(JobEvent::Queue {
            order: vec![JobId(1), JobId(2)],
        });
        c.job_event(JobEvent::State {
            id: JobId(1),
            state: JobState::Running,
        });
        c.job_event(JobEvent::Queue {
            order: vec![JobId(2)],
        });
        c.job_event(JobEvent::Progress {
            id: JobId(1),
            progress: Progress {
                done: Totals::default(),
                total: Totals {
                    files: 1,
                    dirs: 0,
                    bytes: 1,
                },
                current: Some(source),
                bytes_per_sec: 0,
                eta: None,
                checking: false,
            },
        });
        second
    }

    /// How many texts of `window` read `label`; with `buttons`, how many buttons are named so.
    fn count_in(
        window: &impl i_slint_backend_testing::ElementRoot,
        label: &str,
        buttons: bool,
    ) -> usize {
        use i_slint_backend_testing::{AccessibleRole, ElementHandle};

        let role = if buttons {
            AccessibleRole::Button
        } else {
            AccessibleRole::Text
        };
        ElementHandle::find_by_accessible_label(window, label)
            .filter(|found| found.accessible_role() == Some(role))
            .count()
    }

    /// The job panel's own window.
    fn job_window(c: &Controller) -> JobWindow {
        c.panel
            .window
            .borrow()
            .as_ref()
            .map(ComponentHandle::clone_strong)
            .expect("the window of the job panel")
    }

    /// The texts of the job panel's own window that read `label`.
    fn in_job_window(c: &Controller, label: &str) -> usize {
        count_in(&job_window(c), label, false)
    }

    /// Whether the layout has the job panel in its own window, and whether that window shows.
    fn floating(c: &Controller) -> (bool, bool) {
        let wanted = c
            .state
            .borrow()
            .as_ref()
            .is_some_and(|state| state.layout().jobs_window);
        let shows = c
            .panel
            .window
            .borrow()
            .as_ref()
            .is_some_and(|own| own.window().is_visible());
        (wanted, shows)
    }

    #[test]
    fn the_job_panel_goes_to_its_own_window_by_the_menu_and_back_by_its_close_button() {
        let d = Dragging::new();
        let c = &d.controller;
        let in_main = |label: &str| count_in(&d.window, label, false);
        // The file's name shows in the left pane's list, whatever the jobs do.
        let listed = in_main("x.txt");
        assert!(listed >= 1);
        one_copy_runs_and_one_waits(&d);
        // Under the panes at first: the running job's row with its file, and the waiting one's.
        assert_eq!(floating(c), (false, false));
        assert!(c.panel.window.borrow().is_none());
        assert_eq!(in_main("x.txt"), listed + 1, "the job's row names its file");
        assert_eq!(in_main("대기 중"), 1);
        // The timer of the speed graphs runs while jobs are under way.
        assert!(c.panel.speed_timer.running());

        // 보기 ▸ 작업 패널 ▸ 별도 창: the panel leaves the main window for its own, which shows
        // the same rows, in the theme of the main window; the settings keep the choice.
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        assert!(d.window.get_jobs_window());
        assert_eq!(
            in_main("x.txt"),
            listed,
            "the list alone names it there now"
        );
        assert_eq!(in_main("대기 중"), 0);
        assert_eq!(in_job_window(c, "x.txt"), 1);
        assert_eq!(in_job_window(c, "대기 중"), 1);
        let settings = c.settings_text().expect("the settings");
        assert!(settings.contains("jobs_window = true"), "{settings}");
        let own = job_window(c);
        c.choose_theme(ThemeChoice::Dark);
        slint::platform::update_timers_and_animations();
        assert!(own.global::<crate::Theme<'_>>().get_dark());
        c.choose_theme(ThemeChoice::HighContrast);
        slint::platform::update_timers_and_animations();
        assert_eq!(
            ui_bridge::shown_theme(&own),
            crate::theme::Builtin::HighContrast.tokens()
        );
        // The density and the size of text of 보기 ▸ 테마 reach it at once too (THEME-07), and
        // the main window (whose tokens follow them as ui_smoke shows), and the settings keep
        // them.
        c.choose_density(Density::Roomy);
        c.choose_font_scale(FontScale::Largest);
        slint::platform::update_timers_and_animations();
        let roomy = crate::theme::scaled(
            crate::theme::Builtin::HighContrast.tokens(),
            Density::Roomy,
            FontScale::Largest,
        );
        assert_eq!(ui_bridge::shown_theme(&own), roomy);
        assert_eq!(
            (d.window.get_density(), d.window.get_font_scale()),
            (2, 130)
        );
        let settings = c.settings_text().expect("the settings");
        assert!(settings.contains("density = \"roomy\"\n"), "{settings}");
        assert!(settings.contains("font_scale = 130\n"), "{settings}");
        c.choose_density(Density::Normal);
        c.choose_font_scale(FontScale::Normal);
        slint::platform::update_timers_and_animations();
        assert_eq!(
            ui_bridge::shown_theme(&own),
            crate::theme::Builtin::HighContrast.tokens()
        );
        let settings = c.settings_text().expect("the settings");
        assert!(!settings.contains("density"), "{settings}");
        assert!(!settings.contains("font_scale"), "{settings}");
        c.choose_theme(ThemeChoice::Dark);
        slint::platform::update_timers_and_animations();

        // Its close button: the panel is under the panes again, and the settings say so.
        own.window()
            .dispatch_event(slint::platform::WindowEvent::CloseRequested);
        assert_eq!(floating(c), (false, false));
        assert!(!d.window.get_jobs_window());
        assert_eq!(in_main("복사 중"), 1);
        assert_eq!(in_main("대기 중"), 1);
        let settings = c.settings_text().expect("the settings");
        assert!(!settings.contains("jobs_window"), "{settings}");

        // The menu again shows the same window again, not a second one.
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        assert_eq!(in_main("복사 중"), 0);
        assert_eq!(in_job_window(c, "복사 중"), 1);
        assert!(own.window().is_visible(), "the window made first");
        // And the menu once more puts the panel back.
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (false, false));
        assert_eq!(in_main("복사 중"), 1);
        drop(own);
        d.end();
    }

    #[test]
    fn the_job_panel_s_own_window_shows_the_keys_that_move_a_job() {
        use crate::keys::{PanelKey, panel_shortcut};
        use i_slint_backend_testing::{AccessibleRole, ElementHandle};

        let d = Dragging::new();
        let c = &d.controller;
        one_copy_runs_and_one_waits(&d);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        let own = job_window(c);
        // The window was given the keys of this system's table as it was made: the buttons of
        // the job that waits say them (KEY-03).
        for (label, key) in [
            ("작업 순서 위로", PanelKey::MoveUp),
            ("작업 순서 아래로", PanelKey::MoveDown),
        ] {
            let said: Vec<String> = ElementHandle::find_by_accessible_label(&own, label)
                .filter(|found| found.accessible_role() == Some(AccessibleRole::Button))
                .map(|found| found.accessible_description().unwrap_or_default().into())
                .collect();
            let keys = panel_shortcut(key, Os::CURRENT).expect("the panel's table has the key");
            assert_eq!(said, [keys], "{label}");
        }
        drop(own);
        d.end();
    }

    #[test]
    fn the_job_panel_s_own_window_follows_the_jobs_and_waits_under_a_dialog() {
        use rf_jobs::{JobId, JobState};

        let d = Dragging::new();
        let c = &d.controller;
        let second = one_copy_runs_and_one_waits(&d);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        let own = job_window(c);
        // A dialog over the main window (the question before the app ends, with jobs under
        // way) holds the panel there too, until it is answered.
        assert!(!own.get_blocked());
        c.update(AppState::request_close);
        assert_eq!(d.window.get_dialog(), DialogKind::Confirm);
        assert!(own.get_blocked());
        c.update(AppState::dialog_cancelled);
        assert_eq!(d.window.get_dialog(), DialogKind::None);
        assert!(!own.get_blocked());

        // What the jobs tell goes on showing there: the one that waited runs now.
        c.job_event(JobEvent::State {
            id: JobId(2),
            state: JobState::Running,
        });
        c.job_event(JobEvent::Queue { order: Vec::new() });
        assert_eq!(in_job_window(c, "대기 중"), 0);
        assert_eq!(in_job_window(c, "복사 중"), 2);
        // It ends, and is listed there; the button of the list reaches the state as the one
        // under the panes does, and what it changed shows in both places.
        c.job_event(JobEvent::Finished {
            id: JobId(2),
            report: Arc::new(rf_jobs::JobReport::new(JobId(2), &second)),
        });
        assert_eq!(in_job_window(c, "복사 중"), 1);
        assert_eq!(in_job_window(c, "최근 완료 1개"), 1);
        let open = i_slint_backend_testing::ElementHandle::find_by_accessible_label(&own, "펼치기")
            .find(|found| {
                found.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Button)
            })
            .expect("the button of 최근 완료");
        open.invoke_accessible_default_action();
        let opened = c.state.borrow().as_ref().map(AppState::recent_open);
        assert_eq!(opened, Some(true));
        assert_eq!(count_in(&own, "접기", true), 1);
        // Back under the panes, the list is open there too.
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (false, false));
        assert_eq!(count_in(&d.window, "접기", true), 1);
        drop(own);
        d.end();
    }

    #[test]
    fn the_job_panel_opens_in_its_own_window_when_the_settings_say_so() {
        // As at a start: the layout of the last run has the panel in its own window, and the
        // first redraw opens it, with nothing to show yet.
        let d = Dragging::new();
        let c = &d.controller;
        assert!(c.panel.window.borrow().is_none());
        c.update(|state| {
            state.set_jobs_window(true);
            Vec::new()
        });
        assert!(d.window.get_jobs_window());
        assert_eq!(floating(c), (true, true));
        assert_eq!(in_job_window(c, "진행 중인 작업이 없습니다"), 1);
        assert!(!c.panel.speed_timer.running(), "no job, no samples");
        // The app ends: its window goes with the main one.
        c.update(|state| {
            state.begin_quit();
            Vec::new()
        });
        assert_eq!(floating(c), (true, false));
        d.end();
    }

    thread_local! {
        /// What the stand-ins of [`WindowCalls`] were asked on this thread, and whether the
        /// panel's window has the keys, as the window system would say.
        static OWNER_ASKED: Cell<usize> = const { Cell::new(0) };
        static FOCUSED: Cell<usize> = const { Cell::new(0) };
        /// The titles of the main windows brought forward with the keys, in turn.
        static FOCUSED_ON: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static OFF_TASKBAR: Cell<usize> = const { Cell::new(0) };
        static JOB_HAS_KEYS: Cell<bool> = const { Cell::new(false) };
        /// Whom the window system was to tell its last answer; the tests answer for it
        /// ([`answer`]).
        static TOLD: RefCell<Option<Told>> = const { RefCell::new(None) };
        /// What was handed to the UI thread, on the thread that handed it ([`answer`]).
        static POSTED: RefCell<Vec<Posted>> = const { RefCell::new(Vec::new()) };
    }

    /// A window system that is asked and answers later, or never: the test answers for it
    /// ([`answer`]).
    fn asks(_: &JobWindow, _: &MainWindow, told: Told) {
        OWNER_ASKED.with(|asked| asked.set(asked.get() + 1));
        TOLD.with(|kept| *kept.borrow_mut() = Some(told));
    }

    fn focused(main: &MainWindow) {
        FOCUSED.with(|focused| focused.set(focused.get() + 1));
        FOCUSED_ON.with_borrow_mut(|on| on.push(main.get_app_title().into()));
    }

    fn job_has_keys(_: &JobWindow) -> bool {
        JOB_HAS_KEYS.with(Cell::get)
    }

    fn off_taskbar(_: &JobWindow) {
        OFF_TASKBAR.with(|off| off.set(off.get() + 1));
    }

    /// The UI thread's queue, kept on the thread that hands it work; [`answer`] runs it.
    fn posts(_: WindowId, work: Posted) {
        POSTED.with_borrow_mut(|posted| posted.push(work));
    }

    /// The stand-ins, the panel's window having the keys (`job_has_keys_now`) or not.
    fn stand_ins(c: &Controller, job_has_keys_now: bool) {
        JOB_HAS_KEYS.with(|keys| keys.set(job_has_keys_now));
        c.panel.calls.set(WindowCalls {
            set_owner: asks,
            focus: focused,
            has_keys: job_has_keys,
            leave_taskbar: off_taskbar,
            post: posts,
        });
    }

    /// How many times the window system was asked to make the panel's window the main
    /// window's, to bring the main window forward with the keys, and to take the panel's
    /// window off the taskbar.
    fn asked() -> (usize, usize, usize) {
        (
            OWNER_ASKED.with(Cell::get),
            FOCUSED.with(Cell::get),
            OFF_TASKBAR.with(Cell::get),
        )
    }

    /// The panel's own window shows and the window system has made it: the controller asks,
    /// and this gives whom the window system is to tell its answer.
    fn made(c: &Controller) -> Told {
        c.job_window_made(c.panel.show.get());
        TOLD.take().expect("asked, with whom to tell")
    }

    /// The window system tells `told` its answer as X11's worker does, from a thread of its
    /// own; what that hands to the UI thread then runs on `c`, as the event loop runs it.
    fn answer(c: &Controller, told: Told, answer: Result<(), WindowError>) {
        let posted = std::thread::spawn(move || {
            told(answer);
            POSTED.take()
        })
        .join()
        .expect("the worker tells");
        assert_eq!(posted.len(), 1, "the answer goes to the UI thread");
        for work in posted {
            work(c);
        }
    }

    /// The panel's own window comes to the front with the keys at `at`, in a batch of events
    /// with no press in it (the window manager's focus), and the batch is done.
    fn focused_at(c: &Controller, at: Instant) {
        c.job_window_focused(at);
        slint::platform::update_timers_and_animations();
    }

    #[test]
    fn the_job_panel_s_own_window_belongs_to_the_main_window_and_leaves_it_the_keys() {
        let d = Dragging::new();
        let c = &d.controller;
        // The system gives the keys to the window that shows, as it does on Windows and macOS.
        stand_ins(c, true);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        // Until the window system has made the window, it belongs to none.
        assert!(!c.panel.owned.get());
        assert_eq!(asked(), (0, 0, 0));
        // Made: asked, and until the answer comes the window is as it was (M1-09).
        let first = made(c);
        assert!(!c.panel.owned.get());
        assert_eq!(asked(), (1, 0, 0));
        // The answer, later, from the window system's thread: it is the main window's, off the
        // taskbar, and the main window has the keys again: the panel's window opened above it
        // without keeping them.
        answer(c, first, Ok(()));
        assert!(c.panel.owned.get());
        assert_eq!(asked(), (1, 1, 1));
        // Under the panes and out again: each show asks again (macOS lets a child go as it
        // hides, and the shell may give the window its button back).
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (false, false));
        assert!(!c.panel.owned.get());
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        let before = made(c);
        // Out and in again before that answer came: the answer for the show before is let go.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let second = made(c);
        assert_eq!(asked(), (3, 1, 1));
        answer(c, before, Ok(()));
        assert!(!c.panel.owned.get());
        assert_eq!(asked(), (3, 1, 1));
        answer(c, second, Ok(()));
        assert!(c.panel.owned.get());
        assert_eq!(asked(), (3, 2, 2));
        // One hidden before the answer came takes none, and one hidden before the system made
        // it asks nothing.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let hidden = made(c);
        d.window.invoke_command("toggle-jobs-window".into());
        answer(c, hidden, Ok(()));
        assert!(!c.panel.owned.get());
        c.job_window_made(c.panel.show.get());
        assert!(TOLD.take().is_none());
        assert_eq!(asked(), (4, 2, 2));
        d.end();
    }

    #[test]
    fn where_the_job_panel_s_own_window_cannot_belong_to_the_main_one_it_keeps_the_keys() {
        let d = Dragging::new();
        let c = &d.controller;
        stand_ins(c, true);
        // Never answered (a hung X server): it stands on its own and shows, as in M1-09, and
        // keeps the keys the system gave it.
        d.window.invoke_command("toggle-jobs-window".into());
        let _never = made(c);
        focused_at(c, Instant::now());
        assert_eq!(floating(c), (true, true));
        assert!(!c.panel.owned.get());
        assert_eq!(asked(), (1, 0, 0));
        // Refused (Wayland): the same. The main window is not brought forward, which would
        // hide the panel's window behind it.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let refused = made(c);
        answer(c, refused, Err(WindowError::Unsupported));
        focused_at(c, Instant::now());
        assert_eq!(floating(c), (true, true));
        assert!(!c.panel.owned.get());
        assert_eq!(c.panel.hand_back.get(), None);
        assert_eq!(asked(), (2, 0, 0));
        d.end();
    }

    #[test]
    fn an_owned_job_window_the_system_gives_the_keys_late_gives_them_back_once() {
        let d = Dragging::new();
        let c = &d.controller;
        // X11: the answer comes before the window manager has given the new window the keys.
        stand_ins(c, false);
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        assert!(c.panel.owned.get());
        assert_eq!(
            asked(),
            (1, 0, 1),
            "the keys are not the panel's window's: left alone"
        );
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        // The window manager gives them: they go back to the main window, once.
        focused_at(c, until);
        assert_eq!(asked(), (1, 1, 1));
        focused_at(c, until);
        assert_eq!(asked(), (1, 1, 1), "the next time is the user's");
        // Given later than the system gives a new window the keys: the user's, kept.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        focused_at(c, until + Duration::from_millis(1));
        assert_eq!(asked(), (2, 1, 2));
        // F6 into the panel's window before the system gave it the keys: F6's, kept.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        c.give_keys(&Effect::FocusPanel);
        focused_at(c, until);
        assert_eq!(asked(), (3, 1, 3));
        d.end();
    }

    #[test]
    fn a_late_answer_leaves_the_keys_where_the_user_put_them() {
        let d = Dragging::new();
        let c = &d.controller;
        // A slow X server (ssh -X): the panel's window shows with the keys, and the user clicks
        // or types in it before the answer comes. The answer makes it the main window's, off
        // the taskbar, and leaves the keys where the user put them.
        stand_ins(c, true);
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        c.job_window_touched();
        answer(c, told, Ok(()));
        assert!(c.panel.owned.get());
        assert_eq!(asked(), (1, 0, 1));
        assert_eq!(c.panel.hand_back.get(), None);
        // The window manager gives the keys late (X11): the user's press there, before or
        // after the answer, keeps them there too.
        JOB_HAS_KEYS.set(false);
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        c.job_window_touched();
        answer(c, told, Ok(()));
        assert_eq!(c.panel.hand_back.get(), None);
        focused_at(c, Instant::now());
        assert_eq!(asked(), (2, 0, 2));
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        c.job_window_touched();
        focused_at(c, until);
        assert_eq!(asked(), (3, 0, 3));
        // What the user did at a show before is not the next show's: an answer before any
        // press there gives the keys back to the main window.
        JOB_HAS_KEYS.set(true);
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        assert_eq!(asked(), (4, 1, 4));
        d.end();
    }

    #[test]
    fn a_job_window_that_opens_after_the_start_s_front_leaves_it_the_keys() {
        // The start opened A, whose layout has the panel in its own window, and B, the window
        // active at the last end, in front of A with the keys (LAY-07).
        let d = Dragging::new();
        let c = &d.controller;
        let a = c.id();
        let (b, _) = c.show_beside().expect("the new window");
        let b_window = with(b, |c| c.window.upgrade())
            .flatten()
            .expect("B's window");
        d.window.set_app_title("A".into());
        b_window.set_app_title("B".into());
        windows::set_start_front(b);
        window_focused(a);
        assert_eq!(windows::start_front(), Some(b), "A showed first");
        window_focused(b);
        assert_eq!(windows::active(), Some(b));
        // A finds its folders: its panel's window opens, and the system gives it the keys. Its
        // main window does not become the active one, and the keys go back to B, not to A.
        stand_ins(c, true);
        c.update(|state| {
            state.set_jobs_window(true);
            Vec::new()
        });
        assert_eq!(floating(c), (true, true));
        focused_at(c, Instant::now());
        assert_eq!(windows::active(), Some(b));
        let told = made(c);
        answer(c, told, Ok(()));
        assert!(c.panel.owned.get());
        assert_eq!(FOCUSED_ON.take(), ["B"]);
        // The same where the system gives the keys late (X11).
        JOB_HAS_KEYS.set(false);
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        focused_at(c, until);
        assert_eq!(windows::active(), Some(b));
        assert_eq!(FOCUSED_ON.take(), ["B"]);
        // A click into the panel's window while the start's front stands: its focus comes
        // first and leaves B the active one; its press makes the front the user's, and A, the
        // panel's own main window, the active one (keyboard.md, LAY-07).
        assert_eq!(windows::start_front(), Some(b));
        focused_at(c, Instant::now());
        assert_eq!(windows::active(), Some(b));
        c.job_window_touched();
        assert_eq!(windows::start_front(), None);
        assert_eq!(windows::active(), Some(a));
        assert_eq!(FOCUSED_ON.take(), Vec::<&str>::new());
        // Once the user has pressed a key or a mouse button, the front is theirs: the panel's
        // window gives the keys to its own main window, which becomes the active one.
        windows::user_pressed();
        JOB_HAS_KEYS.set(true);
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        focused_at(c, Instant::now());
        assert_eq!(windows::active(), Some(a));
        let told = made(c);
        answer(c, told, Ok(()));
        assert_eq!(FOCUSED_ON.take(), ["A"]);
        // Another main window that the user brings forward after the start's front came there
        // ends it too, as does that window's close.
        windows::set_start_front(b);
        window_focused(b);
        window_focused(a);
        assert_eq!(windows::start_front(), None);
        windows::set_start_front(b);
        let _ = windows::close(b);
        assert_eq!(windows::start_front(), None);
        drop(b_window);
        d.end();
    }

    #[test]
    fn the_click_that_gives_an_owned_job_window_the_keys_keeps_them_there() {
        let d = Dragging::new();
        let c = &d.controller;
        // The answer finds the panel's window without the keys (an X11 window manager that
        // gives them late, an app started behind another).
        stand_ins(c, false);
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        // The user's click into it within the second: its focus comes first and its press in
        // the same batch of events. The keys stay where the click put them, and the next focus
        // is the user's too.
        c.job_window_focused(until);
        c.job_window_touched();
        slint::platform::update_timers_and_animations();
        assert_eq!(asked(), (1, 0, 1));
        focused_at(c, until);
        assert_eq!(asked(), (1, 0, 1));
        // A focus with no press, the window manager's: the keys go back to the main window
        // once that batch is done, not before.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        c.job_window_focused(until);
        assert_eq!(asked(), (2, 0, 2), "not before the batch is done");
        slint::platform::update_timers_and_animations();
        assert_eq!(asked(), (2, 1, 2));
        // Hidden in that batch: nothing goes back.
        d.window.invoke_command("toggle-jobs-window".into());
        d.window.invoke_command("toggle-jobs-window".into());
        let told = made(c);
        answer(c, told, Ok(()));
        let until = c
            .panel
            .hand_back
            .get()
            .expect("the keys go back if the system gives them");
        c.job_window_focused(until);
        d.window.invoke_command("toggle-jobs-window".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(asked(), (3, 1, 3));
        d.end();
    }

    #[test]
    fn the_job_panel_s_own_window_opens_where_it_was_and_the_settings_keep_its_place() {
        let d = Dragging::new();
        let c = &d.controller;
        // As at a start whose settings kept the window's place and size: the layout opens it
        // before the event loop, at its size; as the loop starts, it goes to its place, on the
        // screens the loop tells of (none known here: as saved).
        let saved = Settings {
            job_window: Some(settings::WindowPlace::new(Some((-1500, 220)), (640, 480))),
            ..Settings::default()
        };
        *c.panel.kept.borrow_mut() = WindowKept::job(&saved);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        let own = job_window(c);
        let size = own.window().size().to_logical(own.window().scale_factor());
        assert_eq!((size.width, size.height), (640.0, 480.0));
        c.place_window(&[]);
        assert_eq!(c.panel.kept.borrow().position(), Some((-1500, 220)));
        let settings = c.settings_text().expect("the settings");
        assert!(
            settings.contains("[job_window]\nx = -1500\ny = 220\n"),
            "{settings}"
        );
        // Moved and resized, the settings keep the new place and size.
        c.job_window_moved((100, 200));
        c.job_window_resized(slint::LogicalSize::new(700.0, 500.0));
        let settings = c.settings_text().expect("the settings");
        assert!(
            settings.contains("[job_window]\nx = 100\ny = 200\nwidth = 700\nheight = 500\n"),
            "{settings}"
        );
        // Closed, they keep them still; hidden, it tells nothing.
        own.window()
            .dispatch_event(slint::platform::WindowEvent::CloseRequested);
        assert_eq!(floating(c), (false, false));
        c.job_window_moved((-32000, -32000));
        let settings = c.settings_text().expect("the settings");
        assert!(settings.contains("x = 100\ny = 200\n"), "{settings}");
        drop(own);
        d.end();
    }

    #[test]
    fn the_job_panel_s_own_window_kept_off_every_screen_opens_where_the_system_puts_it() {
        let d = Dragging::new();
        let c = &d.controller;
        // Kept on a screen that is gone: the start opens it before the loop at its size, and
        // the loop, which knows the screens, puts it nowhere (the system's place), at a size
        // that fits the screen there is.
        let saved = Settings {
            job_window: Some(settings::WindowPlace::new(Some((5000, 150)), (900, 900))),
            ..Settings::default()
        };
        *c.panel.kept.borrow_mut() = WindowKept::job(&saved);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(
            c.panel.kept.borrow().position(),
            Some((5000, 150)),
            "not placed yet"
        );
        let screen = Screen {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
            scale: 1.0,
        };
        c.place_window(&[screen]);
        assert_eq!(c.panel.kept.borrow().position(), None);
        let own = job_window(c);
        let size = own.window().size().to_logical(own.window().scale_factor());
        assert_eq!((size.width, size.height), (900.0, 712.0));
        let settings = c.settings_text().expect("the settings");
        assert!(
            settings.contains("[job_window]\nwidth = 900\nheight = 712\n"),
            "{settings}"
        );
        drop(own);
        d.end();
    }

    #[test]
    fn a_job_window_opened_after_the_loop_started_goes_on_the_screens_the_loop_told_of() {
        let d = Dragging::new();
        let c = &d.controller;
        // The loop starts before the layout opens the window (the start's folders are looked
        // at first), and the main window is not made yet: the screens are the loop's.
        let screen = Screen {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
            scale: 1.0,
        };
        c.place_window(&[screen]);
        let saved = Settings {
            job_window: Some(settings::WindowPlace::new(Some((5000, 150)), (900, 900))),
            ..Settings::default()
        };
        *c.panel.kept.borrow_mut() = WindowKept::job(&saved);
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(c.panel.kept.borrow().position(), None);
        let own = job_window(c);
        let size = own.window().size().to_logical(own.window().scale_factor());
        assert_eq!((size.width, size.height), (900.0, 712.0));
        drop(own);
        d.end();
    }

    #[test]
    fn without_a_saved_place_the_job_panel_s_own_window_opens_at_its_own_size() {
        let d = Dragging::new();
        let c = &d.controller;
        d.window.invoke_command("toggle-jobs-window".into());
        assert_eq!(floating(c), (true, true));
        assert_eq!(*c.panel.kept.borrow(), WindowKept::default());
        let settings = c.settings_text().expect("the settings");
        assert!(!settings.contains("job_window"), "{settings}");
        d.end();
    }

    #[test]
    fn a_file_dropped_on_the_button_of_the_toolbar_is_asked_about_under_it() {
        use i_slint_backend_testing::{AccessibleRole, ElementHandle};

        let d = Dragging::of("문서.pdf");
        let find = |key: &str, role: AccessibleRole| {
            let label = ui_bridge::word(&d.window, key);
            slint::platform::update_timers_and_animations();
            ElementHandle::find_by_accessible_label(&d.window, &label)
                .find(|found| found.accessible_role() == Some(role))
        };
        let button = find("toolbar-convert", AccessibleRole::Button).expect("the button");
        let (at, size) = (button.absolute_position(), button.size());
        let middle = slint::LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0);
        let drop_it = || {
            d.drag_row();
            d.move_to(middle);
            assert_eq!(shown_menu(&d), None);
            let hint = ElementHandle::find_by_accessible_label(&d.window, words::drop_converts());
            assert_eq!(hint.count(), 1, "what a drop there does shows");
            d.left(false, middle);
            // What the drop asks for is done in the next turn.
            slint::platform::update_timers_and_animations();
            let name = ui_bridge::word(&d.window, "toolbar-convert");
            assert_eq!(shown_menu(&d), Some(name));
        };
        let waits = || {
            let state = d.controller.state.borrow();
            state
                .as_ref()
                .is_some_and(|state| state.convert_menu_offer(false).is_some())
        };
        let asks = || {
            let state = d.controller.state.borrow();
            let modal = state.as_ref().and_then(|state| state.modal().cloned());
            matches!(modal, Some(Modal::Convert(draft)) if draft.sources.len() == 1)
        };
        // Esc: the file stays what it is.
        drop_it();
        assert!(waits());
        let escape = char::from(slint::platform::Key::Escape).to_string();
        d.window
            .window()
            .dispatch_event(slint::platform::WindowEvent::KeyPressed {
                text: escape.into(),
            });
        assert_eq!(shown_menu(&d), None);
        assert!(!waits() && !asks());
        // A way that needs a password opens its window for the file.
        drop_it();
        let lock = find("convert-lock", AccessibleRole::ListItem).expect("the item");
        lock.invoke_accessible_default_action();
        slint::platform::update_timers_and_animations();
        assert_eq!(shown_menu(&d), None);
        assert!(!waits() && asks());
        d.end();
    }

    #[test]
    fn a_drag_of_rows_goes_out_only_while_the_button_is_down() {
        let dragging = Dragging::new();
        // The key of the 보기 menu here (F10, macOS ⌘J).
        let (chord, _) = keys::bindings(Os::CURRENT)
            .find(|(_, command)| **command == Command::ViewMenu)
            .expect("a key of the 보기 menu");
        let view_key = match chord.press {
            keys::Press::Key(key) => char::from(key).to_string(),
            keys::Press::Char(c) => c.to_string(),
        };
        let menu_shows = || {
            slint::platform::update_timers_and_animations();
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(
                &dragging.window,
                "보기 방식",
            )
            .next()
            .is_some()
        };
        dragging.drag_row();
        // During the drag no key opens a menu, whose loop would take the left button's
        // release: the drag goes on.
        assert!(dragging.controller.key(&view_key, chord.mods, false));
        assert!(!menu_shows());
        assert!(dragging.rows());
        // A right press during the drag (with Shift, or with Windows' menu first, a menu of the
        // system would take the left button's release) ends it with no drop, as File Explorer
        // ends its own, and shows no menu: Slint never sees the press.
        assert!(
            dragging.controller.right_button_pressed(),
            "kept from Slint"
        );
        assert!(!dragging.rows());
        assert!(!dragging.over());
        assert!(!dragging.controller.left_down.get());
        // The pointer that leaves the window then carries nothing out of it (on Windows and
        // macOS the system's drag would drop at once, with no button held).
        dragging.controller.pointer_outside();
        dragging.controller.drag_leaves();
        assert!(dragging.never_went_out());
        // Neither the release of the left button nor a later click on the other pane drops it.
        dragging.move_to(dragging.there);
        dragging.left(false, dragging.there);
        dragging.left(true, dragging.there);
        dragging.left(false, dragging.there);
        assert_eq!(dragging.drops.get(), 0);
        assert!(!dragging.rows());
        // With the left button up, the key opens its menu as before.
        assert!(dragging.controller.key(&view_key, chord.mods, false));
        assert!(menu_shows());
        dragging.end();
    }

    #[test]
    fn esc_ends_a_drag_of_rows_with_no_drop_and_keeps_the_selection() {
        let escape = char::from(slint::platform::Key::Escape).to_string();
        let dragging = Dragging::new();
        let selected = || {
            dragging.controller.state.borrow().as_ref().map(|state| {
                let tab = state.panes()[LEFT].active_tab();
                tab.selection().indices(tab.visible())
            })
        };
        dragging.drag_row();
        assert_eq!(selected(), Some(vec![0]));
        assert!(dragging.controller.key(&escape, Mods::NONE, false));
        assert!(!dragging.rows());
        assert!(!dragging.over());
        assert_eq!(selected(), Some(vec![0]), "the selection stays");
        // The release where the drag was drops nothing, and nothing goes out of the window.
        dragging.left(false, dragging.there);
        assert_eq!(dragging.drops.get(), 0);
        dragging.controller.pointer_outside();
        dragging.controller.drag_leaves();
        assert!(dragging.never_went_out());
        // With no drag, Esc clears the selection as before.
        assert!(dragging.controller.key(&escape, Mods::NONE, false));
        assert_eq!(selected(), Some(Vec::new()));
        dragging.end();
    }
}
