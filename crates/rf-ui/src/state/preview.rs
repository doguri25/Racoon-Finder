//! The preview panel (VIEW-02) and quick look (VIEW-01). A child of [`state`](super), so these
//! methods see the fields of [`AppState`].
//!
//! Both show one item: the row under the cursor of the active pane's tab, in any view mode and
//! with one pane or two. That is the cursor the list placed too: a preview only reads, so the
//! rule that keeps the commands that change files off a row the user has not chosen
//! (`Selection::user_cursor`) does not apply, and the panel shows something as soon as a folder
//! is listed. Nothing is asked while neither shows.
//!
//! [`AppState::follow_preview`] (the controller calls it after every change, as it does
//! [`AppState::follow_active`]) compares that item with the one shown: its path, kind, size and
//! time, and which items a folder counts. When it is another one, it gets a new generation and
//! a worker is asked for its content ([`Effect::Preview`]), which replaces and stops the one
//! asked for before; [`AppState::previewed`] takes only the answer with the generation shown. A
//! link or a special file shows its facts alone, without a worker, and so does a file stored
//! online only (`Attributes::OFFLINE`), which opening would download.
//!
//! The panel needs a window at least [`PREVIEW_MIN_WINDOW`] wide: in a narrower one it hides
//! ([`AppState::set_preview_cramped`]) and asks for nothing, and the setting stays, so it comes
//! back when the window is wide enough; the first time, a notice says so. Turned on by the user
//! (Alt+P, the menu) while the window is too narrow, it says so every time.
//!
//! Of some items more is asked for once their content shows (the same request with another
//! [`Ask`]). Of a folder that is its size. An animation moves in quick look: its frames are asked
//! for there, and [`AppState::next_preview_frame`] goes through them until quick look closes, which
//! lets them go. The panel behind shows the same frame.
//!
//! A sound or a video plays, in quick look at once and in the panel when it is asked to (module
//! [`playing`](super::playing)); of a video a picture is asked for once its facts show. One that
//! changes on the disk while it shows (it is still being written) is asked for again, and shows as
//! it was until the answer comes: what plays goes on. So is a folder once a job has changed something in
//! it, which its own entry need not tell ([`AppState::folder_preview_changed`]).
//!
//! A document of another program shows once that program has drawn it: it is asked to
//! ([`DocumentOrder::Show`]) and tells what it draws ([`AppState::document_news`]) for as long as the
//! document shows. The end of that is [`Effect::StopPreview`], or the request for another item.
//!
//! Quick look opens on Space (and ⌘Y on macOS; while a name is being typed Space types, see
//! `keys::pane_command`) over the item, and takes every key while it shows
//! ([`AppState::quick_look_key`]): ← and → put the cursor on the file before or after, in the
//! order of the rows, past the folders (a folder it opened on shows its count); Space, Esc and
//! ⌘Y close it. It closes too when there is nothing left to show, when a window opens over the
//! main window, and when the active pane, its tab or its folder changes.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use rf_archive::Format;
use rf_core::{Attributes, Entry, EntryKind, VPath};
use rf_platform::document::Turn;
use rf_preview::PictureKind;
use rf_preview::media::MediaKind;
use rf_vfs::VisibilityFilter;

use super::motion::{Frames, Playing};
use super::playing::PlayingWork;
use super::{AppState, Effect};
use crate::keys::QuickLookKey;
use crate::pane::{TabPlace, next_generation};
use crate::preview::{
    Ask, DocumentAsk, DocumentNews, DocumentPreview, Drawer, PreviewContent, PreviewRequest,
    Previewed, reads_well,
};
use crate::selection::Pick;
use crate::words;

/// The narrowest window that shows the preview panel; in a narrower one it hides.
pub const PREVIEW_MIN_WINDOW: f32 = 1000.0;
/// The preview panel's width: this share of the window's, from [`PREVIEW_MIN_WIDTH`] to
/// [`PREVIEW_MAX_WIDTH`].
pub const PREVIEW_SHARE: f32 = 0.2;
pub const PREVIEW_MIN_WIDTH: f32 = 200.0;
pub const PREVIEW_MAX_WIDTH: f32 = 360.0;

/// The width of the preview panel in a window `window_width` wide (logical pixels), or `None`
/// when the window is too narrow for it ([`PREVIEW_MIN_WINDOW`]).
pub fn preview_width(window_width: f32) -> Option<f32> {
    (window_width >= PREVIEW_MIN_WINDOW)
        .then(|| (window_width * PREVIEW_SHARE).clamp(PREVIEW_MIN_WIDTH, PREVIEW_MAX_WIDTH))
}

/// Something for the program that draws the document that shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocumentOrder {
    /// It is to draw this one, in the place of the one before.
    Show(DocumentAsk),
    Turn(Turn),
}

/// What the preview shows, where quick look opened, and whether the window has room for the
/// panel.
#[derive(Debug, Default)]
pub(super) struct PreviewWork {
    shown: Option<Shown>,
    quick_look: Option<QuickLookAt>,
    /// The window is too narrow for the panel ([`PREVIEW_MIN_WINDOW`]).
    cramped: bool,
    /// The notice that the panel hid for the window's width has shown (once is enough while the
    /// window hides it by itself).
    cramped_told: bool,
    /// A job changed what is in the folder that shows while the folders of the tabs rested.
    recount: bool,
    /// What plays of the item (module `playing`).
    pub(super) playing: PlayingWork,
}

/// The sound or the video that shows, when it can play: the number of its request, where it is and
/// how long it says that it is.
#[derive(Debug)]
pub(super) struct Playable {
    pub item: u64,
    pub path: PathBuf,
    pub kind: MediaKind,
    pub length: Option<Duration>,
}

/// The item the preview shows.
#[derive(Debug)]
struct Shown {
    target: Target,
    entry: Entry,
    generation: u64,
    /// `None` while a worker makes it.
    content: Option<PreviewContent>,
    rest: Rest,
    renewal: Renewal,
    /// How many pictures of a document came.
    pictures: usize,
}

/// How far a sound, a video or a folder that changed while it shows is made anew.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Renewal {
    #[default]
    None,
    /// What shows is how it was; a worker reads it again.
    Asked,
    /// It is as it is now, all but its picture.
    ButPicture,
}

/// What is asked for once the content shows: the frames of an animation, for quick look, or the
/// size of a folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Rest {
    #[default]
    Unasked,
    Asked,
    /// It is in the content that shows, or there is none. The frame that shows of an animation.
    Known(Playing),
}

impl Shown {
    /// Whether `target` is this sound or video, which changed on the disk.
    fn may_go_on_as(&self, target: &Target) -> bool {
        matches!(self.content, Some(PreviewContent::Media(_)))
            && self.target.path == target.path
            && self.target.kind == target.kind
            && !target.online_only
    }

    /// Whether a worker makes something of it, or a program draws it.
    fn waits(&self) -> bool {
        self.content.is_none()
            || self.rest == Rest::Asked
            || self.renewal == Renewal::Asked
            || self.is_drawn_by_a_program()
    }

    fn is_drawn_by_a_program(&self) -> bool {
        matches!(
            self.content,
            Some(PreviewContent::Document(DocumentPreview::Drawn {
                by: Drawer::Program(_),
                ..
            }))
        )
    }

    /// The frames of the animation, and the one that shows.
    fn playing(&mut self) -> Option<(&Frames, &mut Playing)> {
        match (&self.content, &mut self.rest) {
            (Some(PreviewContent::Image(image)), Rest::Known(playing)) => {
                Some((&image.frames, playing))
            }
            _ => None,
        }
    }

    fn request(&self, ask: Ask) -> PreviewRequest {
        PreviewRequest {
            generation: self.generation,
            path: self.target.path.clone(),
            kind: self.target.kind,
            filter: self.target.filter,
            ask,
        }
    }
}

/// What makes an item another one for the preview: a change of any of these is previewed anew.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    path: VPath,
    kind: EntryKind,
    size: u64,
    modified: Option<SystemTime>,
    /// Which items show, of a folder and of an archive; that of any other file says nothing.
    filter: VisibilityFilter,
    /// A file stored online only, which opening would download: it shows its facts alone.
    online_only: bool,
}

/// The tab quick look opened in: pane `side`'s tab `tab` at `place`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct QuickLookAt {
    side: usize,
    tab: u64,
    place: TabPlace,
}

/// What the preview panel and quick look show ([`AppState::preview`]).
#[derive(Clone, Copy, Debug)]
pub struct PreviewShown<'a> {
    pub entry: &'a Entry,
    /// `None` while a worker makes it.
    pub content: Option<&'a PreviewContent>,
    /// The generation of the item's request: a new one for every item shown.
    pub generation: u64,
    /// The number of the frame that shows of an animation, among those of its image; how many
    /// pictures came so far of a document that a program draws.
    pub frame: usize,
}

impl AppState {
    /// What the preview panel and quick look show, while one of them does and the active pane
    /// has a cursor.
    pub fn preview(&self) -> Option<PreviewShown<'_>> {
        self.preview.shown.as_ref().map(|shown| PreviewShown {
            entry: &shown.entry,
            content: shown.content.as_ref(),
            generation: shown.generation,
            frame: match shown.rest {
                _ if shown.pictures > 0 => shown.pictures,
                Rest::Known(playing) => playing.frame(),
                _ => 0,
            },
        })
    }

    /// When the next frame of the animation in quick look is to show
    /// ([`AppState::next_preview_frame`]); `None` while nothing moves.
    pub fn preview_frame_due(&self) -> Option<Instant> {
        match self.preview.shown.as_ref()?.rest {
            Rest::Known(playing) => playing.until(),
            _ => None,
        }
    }

    /// It is `now`: the next frame of the animation in quick look shows, when it is time.
    pub fn next_preview_frame(&mut self, now: Instant) {
        let shown = self.preview.shown.as_mut();
        if let Some((frames, playing)) = shown.and_then(Shown::playing) {
            playing.tick(frames, now);
        }
    }

    /// The sound or the video that shows, when it can play: one in an archive only shows.
    pub(super) fn playable(&self) -> Option<Playable> {
        let shown = self.preview.shown.as_ref()?;
        let Some(PreviewContent::Media(media)) = &shown.content else {
            return None;
        };
        Some(Playable {
            item: shown.generation,
            path: shown.target.path.as_local()?.to_path_buf(),
            kind: media.kind,
            length: media.about.length,
        })
    }

    /// Whether quick look shows.
    pub fn quick_look_open(&self) -> bool {
        self.preview.quick_look.is_some()
    }

    /// Whether the preview panel shows: it is on, and the window has room for it.
    pub fn preview_panel_shows(&self) -> bool {
        self.layout.preview && !self.preview.cramped
    }

    /// Whether the window is too narrow for the preview panel.
    pub fn preview_cramped(&self) -> bool {
        self.preview.cramped
    }

    /// The window became too narrow for the preview panel (`cramped`), or wide enough again:
    /// the panel hides or shows as its setting says, and the first time it hides, a notice says
    /// why.
    pub fn set_preview_cramped(&mut self, cramped: bool) -> Vec<Effect> {
        self.preview.cramped = cramped;
        self.tell_cramped(false)
    }

    /// The notice that the panel is on but hidden for the window's width: once for the
    /// window's own hiding, and every time the user turns it on (`asked`).
    pub(super) fn tell_cramped(&mut self, asked: bool) -> Vec<Effect> {
        if self.layout.preview && self.preview.cramped && (asked || !self.preview.cramped_told) {
            self.preview.cramped_told = true;
            return vec![Effect::Notice(words::preview_no_room().to_owned())];
        }
        Vec::new()
    }

    /// Whether a name is being typed to select in the active pane at `now`
    /// ([`Tab::typing`](crate::pane::Tab::typing)): a Space then types.
    pub fn typing(&self, now: Instant) -> bool {
        self.tab(self.active).typing(now)
    }

    /// Makes the preview follow the active pane's cursor (module docs): the request for the
    /// item it is on now, when that is another one and the panel or quick look shows, or the
    /// end of the request under way when there is nothing to show any more. What plays follows it.
    pub fn follow_preview(&mut self) -> Vec<Effect> {
        let mut effects = self.follow_item();
        effects.extend(self.follow_playing());
        effects
    }

    fn follow_item(&mut self) -> Vec<Effect> {
        if self.quick_look_strays() {
            self.preview.quick_look = None;
        }
        let wanted = self.preview_panel_shows() || self.preview.quick_look.is_some();
        let target = self.preview_target();
        let target = target.filter(|(target, _)| wanted && !self.is_being_ejected(&target.path));
        let Some((target, entry)) = target else {
            // Quick look has nothing to show.
            self.preview.quick_look = None;
            return match self.preview.shown.take() {
                Some(shown) if shown.waits() => vec![Effect::StopPreview],
                _ => Vec::new(),
            };
        };
        if let Some(shown) = &mut self.preview.shown
            && shown.target == target
        {
            // The same item; its other facts (a new attribute) show as they are now.
            shown.entry = entry;
            return self.follow_rest();
        }
        if let Some(shown) = &mut self.preview.shown
            && shown.may_go_on_as(&target)
        {
            let last = std::mem::replace(&mut shown.generation, next_generation());
            shown.target = target;
            shown.entry = entry;
            shown.rest = Rest::Unasked;
            shown.renewal = Renewal::Asked;
            let effects = vec![Effect::Preview(shown.request(Ask::First))];
            let now = shown.generation;
            self.playing_changed(last, now);
            return effects;
        }
        let generation = next_generation();
        let mut effects = Vec::new();
        let online_only = target.online_only;
        let content = if matches!(target.kind, EntryKind::File | EntryKind::Dir) && !online_only {
            None
        } else {
            // The request for the item before is of no use now.
            if self.preview.shown.as_ref().is_some_and(Shown::waits) {
                effects.push(Effect::StopPreview);
            }
            Some(if online_only {
                PreviewContent::OnlineOnly
            } else {
                PreviewContent::Plain
            })
        };
        let shown = Shown {
            target,
            entry,
            generation,
            content,
            rest: Rest::default(),
            renewal: Renewal::None,
            pictures: 0,
        };
        if shown.content.is_none() {
            effects.push(Effect::Preview(shown.request(Ask::First)));
        }
        self.preview.shown = Some(shown);
        effects
    }

    /// A job changed what is in `folders`. The folder that shows is counted anew when that is it, or is in
    /// it; it shows as it was meanwhile.
    ///
    /// While the folders of the tabs rest it waits for them ([`AppState::folder_preview_wakes`]).
    pub(super) fn folder_preview_changed(&mut self, folders: &[VPath]) -> Option<Effect> {
        let shown = self.preview.shown.as_mut().filter(|_| !self.quitting)?;
        let path = &shown.target.path;
        let counts = shown.target.kind == EntryKind::Dir
            && folders.iter().any(|folder| folder.starts_with(path));
        if !counts {
            return None;
        }
        if self.folders_rest {
            self.preview.recount = true;
            return None;
        }
        shown.generation = next_generation();
        shown.rest = Rest::Unasked;
        shown.renewal = Renewal::Asked;
        Some(Effect::Preview(shown.request(Ask::First)))
    }

    /// The folders of the tabs rest no longer: the folder that shows is counted anew if a job changed what
    /// is in it meanwhile.
    pub(super) fn folder_preview_wakes(&mut self) -> Option<Effect> {
        if !std::mem::take(&mut self.preview.recount) {
            return None;
        }
        let folder = self.preview.shown.as_ref()?.target.path.clone();
        self.folder_preview_changed(&[folder])
    }

    /// Asks for the size of the folder that shows, for a picture of a video or a document, and for the
    /// frames of the picture in quick look, when it can be an animation; lets them go once quick look has
    /// closed.
    fn follow_rest(&mut self) -> Vec<Effect> {
        let open = self.preview.quick_look.is_some();
        let Some(shown) = &mut self.preview.shown else {
            return Vec::new();
        };
        if shown.renewal == Renewal::Asked {
            return Vec::new();
        }
        let old_picture = shown.renewal == Renewal::ButPicture;
        let ask = match &mut shown.content {
            Some(PreviewContent::Folder { count, .. }) => Ask::Size(*count),
            Some(PreviewContent::Media(media))
                if media.kind == MediaKind::Video
                    && (media.still.is_none() || old_picture)
                    && shown.target.path.as_local().is_some() =>
            {
                Ask::Still
            }
            Some(PreviewContent::Document(DocumentPreview::Drawn { by, .. })) => {
                // In a window that waits out of sight no program is kept for it; what it drew stays.
                if self.background && *by != Drawer::System {
                    return match std::mem::take(&mut shown.rest) {
                        Rest::Unasked => Vec::new(),
                        _ => vec![Effect::StopPreview],
                    };
                }
                if shown.rest != Rest::Unasked {
                    return Vec::new();
                }
                let Drawer::Program(handler) = by else {
                    shown.rest = Rest::Asked;
                    return vec![Effect::Preview(shown.request(Ask::Page))];
                };
                shown.rest = Rest::Known(Playing::default());
                return vec![Effect::Document(DocumentOrder::Show(DocumentAsk {
                    generation: shown.generation,
                    path: shown.target.path.clone(),
                    handler: handler.clone(),
                }))];
            }
            Some(PreviewContent::Image(image)) if !open => {
                image.frames = Vec::new();
                return match std::mem::take(&mut shown.rest) {
                    Rest::Asked => vec![Effect::StopPreview],
                    _ => Vec::new(),
                };
            }
            Some(PreviewContent::Image(_)) => {
                let kind = PictureKind::of_name(shown.entry.shown_name());
                if !kind.is_some_and(PictureKind::may_move) {
                    return Vec::new();
                }
                Ask::Motion
            }
            _ => return Vec::new(),
        };
        if shown.rest != Rest::Unasked {
            return Vec::new();
        }
        shown.rest = Rest::Asked;
        vec![Effect::Preview(shown.request(ask))]
    }

    /// Takes what a worker made of a request ([`Effect::Preview`]), at `now`: only the one for the
    /// item shown, by its generation, or the rest of it.
    pub fn previewed(&mut self, previewed: Previewed, now: Instant) -> Vec<Effect> {
        let Some(shown) = &mut self.preview.shown else {
            return Vec::new();
        };
        if shown.generation != previewed.generation {
            return Vec::new();
        }
        if shown.renewal == Renewal::Asked {
            shown.renewal = Renewal::None;
            let last = shown.content.replace(previewed.content);
            if let (Some(PreviewContent::Media(new)), Some(PreviewContent::Media(last))) =
                (&mut shown.content, last)
                && new.kind == MediaKind::Video
                && new.still.is_none()
                && last.still.is_some()
            {
                new.still = last.still;
                shown.renewal = Renewal::ButPicture;
            }
        } else if shown.content.is_none() {
            shown.content = Some(previewed.content);
        } else if shown.rest == Rest::Asked {
            shown.renewal = Renewal::None;
            shown.rest = Rest::Known(Playing::default());
            match (&mut shown.content, previewed.content) {
                (Some(PreviewContent::Media(media)), PreviewContent::Image(still)) => {
                    media.still = Some(still);
                }
                (Some(PreviewContent::Document(document)), page) => match (document, page) {
                    (DocumentPreview::Drawn { picture, .. }, PreviewContent::Image(page)) => {
                        *picture = Some(page);
                    }
                    _ => shown.content = Some(PreviewContent::Unavailable),
                },
                (content, PreviewContent::Image(image)) if !image.frames.is_empty() => {
                    shown.rest = Rest::Known(Playing::start(&image.frames, now));
                    *content = Some(PreviewContent::Image(image));
                }
                (content, folder @ PreviewContent::Folder { .. }) => *content = Some(folder),
                // There is nothing more of it.
                _ => {}
            }
        }
        Vec::new()
    }

    /// What becomes of the document that a program draws: only of the one that shows, by its
    /// generation.
    pub fn document_news(&mut self, generation: u64, news: DocumentNews) -> Vec<Effect> {
        let shown = self.preview.shown.as_mut();
        let Some(shown) = shown.filter(|shown| shown.generation == generation) else {
            return Vec::new();
        };
        if let Some(PreviewContent::Document(DocumentPreview::Drawn { picture, ended, .. })) =
            &mut shown.content
        {
            match news {
                DocumentNews::Picture(now) => {
                    *picture = Some(now);
                    // It may be drawn again, after a rest.
                    *ended = false;
                    shown.pictures += 1;
                }
                DocumentNews::Over(_) if picture.is_some() => *ended = true,
                DocumentNews::Over(_) if reads_well(shown.entry.shown_name()) => {
                    shown.content = None;
                    shown.rest = Rest::Unasked;
                    return vec![Effect::Preview(shown.request(Ask::Letters))];
                }
                DocumentNews::Over(content) => shown.content = Some(content),
            }
        }
        Vec::new()
    }

    /// The user may have let the document that shows through since it was kept from its program: no
    /// listing tells of that. It is looked at again, and shows as it was meanwhile.
    pub(super) fn look_again_at_document(&mut self) -> Option<Effect> {
        let shown = self.preview.shown.as_mut()?;
        let is_kept = matches!(
            shown.content,
            Some(PreviewContent::Document(
                DocumentPreview::Withheld(_) | DocumentPreview::Paused
            ))
        );
        if !is_kept || shown.renewal == Renewal::Asked {
            return None;
        }
        shown.generation = next_generation();
        shown.renewal = Renewal::Asked;
        Some(Effect::Preview(shown.request(Ask::First)))
    }

    /// Goes somewhere else in the document that shows, when a program draws it.
    pub fn turn_document(&mut self, turn: Turn) -> Vec<Effect> {
        let shown = self.preview.shown.as_ref();
        if shown.is_some_and(Shown::is_drawn_by_a_program) {
            return vec![Effect::Document(DocumentOrder::Turn(turn))];
        }
        Vec::new()
    }

    /// A key while quick look shows ([`keys::quick_look_key`](crate::keys::quick_look_key)).
    pub fn quick_look_key(&mut self, key: QuickLookKey) -> Vec<Effect> {
        match key {
            QuickLookKey::Close => {
                self.close_quick_look();
                Vec::new()
            }
            QuickLookKey::Previous => self.quick_look_step(false),
            QuickLookKey::Next => self.quick_look_step(true),
            QuickLookKey::View => self.view_shown(self.active),
            QuickLookKey::Play => self.toggle_player(),
            QuickLookKey::Back => self.step_player(false),
            QuickLookKey::Ahead => self.step_player(true),
            QuickLookKey::Louder => self.step_volume(true),
            QuickLookKey::Softer => self.step_volume(false),
            QuickLookKey::Mute => self.toggle_mute(),
        }
    }

    /// Closes quick look (its close button, a click beside it, its keys).
    pub fn close_quick_look(&mut self) {
        self.preview.quick_look = None;
    }

    /// Space (⌘Y): opens quick look over the cursor's row of pane `side`, or closes it. Nothing
    /// to show (no row), nothing opens.
    pub(super) fn toggle_quick_look(&mut self, side: usize) -> Vec<Effect> {
        if self.preview.quick_look.take().is_some() {
            return Vec::new();
        }
        let tab = self.tab(side);
        if tab.selection().cursor().is_some() {
            self.preview.quick_look = Some(QuickLookAt {
                side,
                tab: tab.id(),
                place: tab.place(),
            });
        }
        Vec::new()
    }

    /// ← or → in quick look: the cursor goes to the file before or after its row, past the
    /// folders, and that file alone is selected (as the arrows of the list would select it); at
    /// the first or last file it stays.
    fn quick_look_step(&mut self, forward: bool) -> Vec<Effect> {
        let Some(side) = self.preview.quick_look.as_ref().map(|at| at.side) else {
            return Vec::new();
        };
        let (selection, rows) = self.tab_mut(side).selection_mut();
        let Some(from) = selection.cursor() else {
            return Vec::new();
        };
        let file = |i: &usize| rows[*i].kind != EntryKind::Dir;
        let found = if forward {
            (from + 1..rows.len()).find(file)
        } else {
            (0..from).rev().find(file)
        };
        let Some(row) = found else {
            return Vec::new();
        };
        selection.go_to(row, Pick::Select, rows);
        vec![Effect::ScrollTo { side, row }]
    }

    /// Whether quick look is to close: a window shows over the main window, the app ends, or
    /// the active pane, its tab or its folder is not the one it opened in.
    fn quick_look_strays(&self) -> bool {
        let Some(at) = &self.preview.quick_look else {
            return false;
        };
        let tab = self.tab(self.active);
        self.modal.is_some()
            || self.quitting
            || at.side != self.active
            || at.tab != tab.id()
            || at.place != tab.place()
    }

    /// The item under the active pane's cursor, and what makes it the one it is.
    fn preview_target(&self) -> Option<(Target, Entry)> {
        let tab = self.tab(self.active);
        // The rows of a list of the shell (the trash's items, the drives) are no files to read.
        if rf_vfs::ShellPlace::of(tab.location()).is_some() {
            return None;
        }
        let entry = tab.visible().get(tab.selection().cursor()?)?;
        let lists = entry.kind != EntryKind::File || Format::is_archive_name(&entry.name);
        let target = Target {
            path: tab.path_of(entry)?,
            kind: entry.kind,
            size: entry.size,
            modified: entry.modified,
            filter: if lists {
                tab.filter()
            } else {
                VisibilityFilter::default()
            },
            online_only: entry.kind == EntryKind::File
                && entry.attributes.contains(Attributes::OFFLINE),
        };
        Some((target, Entry::clone(entry)))
    }
}
