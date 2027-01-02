//! The settings kept between runs, in `settings.toml` in the app's config folder
//! (`AppPaths::config_dir`): every main window open as the app last ended (`[[windows]]`,
//! LAY-07, [`WindowSession`], in the order they opened, and which one was active,
//! `active_window`), each with its size, place and maximized state (`window`, `window_at`,
//! `maximized`), whether hidden items show and whether the names show their extensions
//! (`hide_extensions`, NAV-11), its layout (`[windows.layout]`, with the folder tree's mode,
//! `tree`, LAY-03, the job panel's place, `jobs_window`, LAY-09, and the toolbar,
//! `hide_toolbar`, LAY-10) and the tabs of both panes (in their order, pinned or not) and which
//! one has the keyboard; then what every window shares: the theme, the place and size of the job
//! panel's own window (`job_window`, LAY-09), the destination picker's recent targets, the views
//! remembered per folder
//! (`[[folder_views]]`, NAV-10: at most `state::MAX_FOLDER_VIEWS`, the one used longest ago
//! first), and the choices of 보기 ▸ 설정: what a drop does without a modifier key
//! (`drag_default`, DND-02), whether a dragged move offers its undo (`move_undo_toast`, DND-07),
//! whether a right click shows Windows' menu first (`system_menu_first`, OPS-05) and whether the
//! icon views show thumbnails (`show_thumbnails`, VIEW-09), whether the items show the system's icons
//! (`system_icons`, THEME-08), whether a long press opens the menu
//! (`long_press`, with its delay `long_press_ms`, PICK-02), whether the rows show checkboxes
//! (`checkbox_select`, NAV-15), whether they mark a name whose letters are split
//! (`mark_split_names`, I18N-04), how the filter box takes its text (`filter_by`, FIND-01), which rows the
//! flat view has (`flat_view`, FIND-06), what a copy or a move does about an item that fails
//! (`on_error`, XFER-09), which transfers are read back, by what they are compared, which jobs run
//! at the same time and whether copies join split names (`[transfers]`, XFER-08, XFER-02, I18N-04), the rules that give many items their names, those used last and
//! those kept by name (`[rename]`, REN-06), where the destination picker starts (`pick_start`,
//! PICK-05) and where a folder another program asks the app to open goes (`open_in`, WINX-05), and on Windows
//! whether the app stands in for File Explorer (`replace_explorer`, WINX-01), Win+E too
//! (`win_e`, WINX-07), with the key that escapes to File Explorer (`escape_key`, WINX-08), and
//! what Win+E opens (`win_e_opens`, WINX-07), whether the app starts at sign-in and waits in the
//! tray (`resident`, WINX-04), whether it is the file viewer of macOS (`file_viewer`, MACX-01), and whether it looks for a newer version by itself
//! (`check_updates`), whether the folders of a list are counted for the column of the sizes and whether
//! bars show there (`[sizes]`, META-06); whether the services of AI are used, which one, and the folders
//! whose files never go to one (`[ai]`, AI-01, [`AiSettings`]: a key is never in this file); the language the app speaks (`language`, I18N-01), which takes effect at
//! the next start; and the sidebar's favorites the user
//! keeps (`[[favorites]]`, NAV-05: none until the user first edits the list, then the whole list),
//! the last ten folders visited (`recent_folders`) and whether their group is folded
//! (`recent_folded`), as the labels and tags may be (`labels_folded`).
//!
//! The file carries its version (`version`, [`SETTINGS_VERSION`], INST-08). One without the key
//! is version 0: [`migrate`] brings it to the current version when it is read, and the next save
//! writes the key, so the file is upgraded in place by the save after the run that read it. A
//! file of a newer version that this version can read all the same (every known key falls back
//! to its default, the keys it does not know stay in `extra`) is kept as it is, its version
//! with it, and is not backed up.
//!
//! [`load`] reads them once at the start, before the window shows; nothing here fails the start.
//! A file that cannot be used (it does not parse, is not text, or is far too large; a newer
//! version's included, when even that tolerant read fails) is moved, never copied over, to
//! `settings.toml.bak-<YYYYMMDD-HHMMSS>` in the local time of the move (a name taken gets `-2`,
//! `-3`, … after it), and the app starts with the defaults and tells where the file went
//! ([`Loaded::backup`]). A file that is there but cannot be read, or cannot be moved, is left
//! alone: the app starts with the defaults and does not save over it ([`Loaded::writable`]), so
//! a save never replaces a file that was not backed up first.
//!
//! [`Saver`](crate::config_file::Saver) writes them atomically, on worker threads, one at a time: to `settings.toml.tmp` in
//! the same folder, synced to the disk, then renamed over the old file, so a crash leaves the
//! old settings or the new ones, never half a file.
//!
//! A newer version's settings read as well as they can: keys this version does not know are
//! kept in the `extra` tables and written back, a known key with a value this version does not
//! know (a new theme) takes its default, and a tab whose folder this version cannot read stays
//! in the file. Running an older version in between loses as little as it can. The other way
//! round, a file of an older version (the first demo's, without `[layout]` or `pinned`) opens
//! with the default layout and no tab pinned, one without `[[folder_views]]` with no view
//! remembered, one without `hide_extensions` with the extensions shown, and one without the
//! choices of 보기 ▸ 설정 with a drop that moves, the undo offered, the app's menu first, the
//! thumbnails shown and a transfer that carries on past an item that fails. A
//! folder view falls back one key at a time too: a mode or a key of the order this
//! version does not know shows as the default one, and a column it does not know is left out of
//! the view; all of them are kept as written (`UnknownParts`) and written back, until the user
//! changes that part here, and the keys of a newer version stay in its `extra`.
//!
//! Folders are stored as `VPath::to_uri`, which reads back losslessly with `VPath::parse`.

mod ai;

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};

use rf_core::{Os, VPath};
use rf_jobs::{Scheduling, TransferMode, Verify};
use rf_rename::{MAX_RULES, Rule};
use rf_search::PatternSyntax;
use rf_vfs::{PackFormat, SortBy, SortOrder, SortSpec, Strength};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use crate::batch::MAX_PRESETS;
use crate::config_file::{ConfigFile, Rename, local_now, rename_retrying};
use crate::pane::Flat;
use crate::state::{
    Column, DEFAULT_THUMB_SIZE, FolderView, Layout, SavedPlace, ShownColumn, StoredView, TreeMode,
    UnknownParts, ViewMode, ViewStore,
};

pub use ai::{AiSettings, NeverList};

/// The name of the settings file in the config folder.
pub const FILE_NAME: &str = "settings.toml";
/// The version of the settings file this build writes (INST-08). Version 0 is a file without the
/// key; 1 added the key; 2 replaced `[layout] hide_tree` (a flag) with `tree`, the folder tree's
/// mode (LAY-03); 3 moved what was the one window's (its place and size, its tabs, its layout,
/// its hidden items and extensions) into a list of windows, `[[windows]]` (LAY-07).
///
/// The builds of version 2 (0.5.0) read a file of version 3 as a newer one, as far as they
/// can: not backed up, the keys that every window shares as they are, and the one window they
/// open at its defaults (the system's place and size, the default layout, the home and documents
/// folders), as they know no `[[windows]]`. They keep the list as a key they do not know, and
/// write it back, with the version, beside their own window's keys: the next start of a build of
/// version 3 opens the windows of that list, and keeps the keys of the version 2 build's window
/// as keys it does not know. No build goes back from version 3 to version 2.
pub const SETTINGS_VERSION: u32 = 3;
/// The file: [`crate::config_file`] reads and writes it. One of more than 4 MB is no file this app
/// wrote; it is treated as broken. The views of a thousand folders of the longest paths kept
/// (`state::MAX_FOLDER_URI`) stay below it.
pub const FILE: ConfigFile = ConfigFile {
    name: FILE_NAME,
    limit: 4 * 1024 * 1024,
};

/// The smallest window size, in logical pixels (the main window's `min-width`/`min-height`).
pub const MIN_WINDOW: (u32, u32) = (900, 560);
/// The largest window size taken from the file, in logical pixels: a hand-edited size beyond it
/// would ask the window system for a window it cannot make.
pub const MAX_WINDOW: (u32, u32) = (16_384, 16_384);
/// The smallest size of the job panel's own window, in logical pixels (`JobWindow`'s
/// `min-width`/`min-height`).
pub const MIN_JOB_WINDOW: (u32, u32) = (520, 460);

/// The smallest size of the photo viewer's window and of the text viewer's, in logical pixels
/// (the `min-width`/`min-height` of `PhotoWindow` and `TextWindow`).
pub const MIN_VIEWER_WINDOW: (u32, u32) = (640, 420);

/// The smallest size of the window that compares two folders, in logical pixels (the
/// `min-width`/`min-height` of `CompareWindow`).
pub const MIN_COMPARE_WINDOW: (u32, u32) = (760, 520);

/// That of the window that finds duplicate files, likewise (`DupsWindow`).
pub const MIN_DUPS_WINDOW: (u32, u32) = (760, 520);

/// That of the window that shows what takes the room of a disk, likewise (`UsageWindow`).
pub const MIN_USAGE_WINDOW: (u32, u32) = (760, 520);

/// The theme the windows show (`theme::builtin` gives its tokens). The file tells it with two
/// keys ([`KeptTheme`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "KeptTheme", into = "KeptTheme")]
pub enum ThemeChoice {
    /// As the system is set, without light: high contrast while it asks for it, else light or
    /// dark.
    System,
    Light,
    Dark,
    /// White on black with a yellow accent (THEME-01).
    HighContrast,
    /// 빛 (THEME-02): as the system is set, with light: [`ThemeChoice::Aurora`] or
    /// [`ThemeChoice::Hologram`], and high contrast while the system asks for it.
    #[default]
    Glow,
    Aurora,
    Deep,
    Dusk,
    Firefly,
    Hologram,
    Dew,
    Moon,
    Dawn,
    /// The theme of the user's own file (THEME-05).
    Own,
}

/// How the settings file tells a [`ThemeChoice`]: `theme`, the key every version knows, says
/// `"system"`, `"light"`, `"dark"` or `"high-contrast"`, and `theme_preset`, since the themes of
/// light, which of those. A build before them shows the plain theme nearest to it, leaves
/// `theme_preset` as it is, and changes `theme` when the user chooses there: the two no longer
/// agree then, and `theme` counts. A file with neither key, or with `theme = "system"` alone (which
/// every earlier build writes for who never chose), is 빛.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct KeptTheme {
    #[serde(default, deserialize_with = "or_default")]
    theme: PlainTheme,
    #[serde(
        default,
        skip_serializing_if = "is_default",
        deserialize_with = "or_default"
    )]
    theme_preset: ThemePreset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum PlainTheme {
    #[default]
    System,
    Light,
    Dark,
    HighContrast,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ThemePreset {
    /// The key is not there, or says what this version does not know.
    #[default]
    None,
    /// `theme` as it is: 시스템 설정 따르기, chosen since there is 빛.
    Plain,
    Aurora,
    Deep,
    Dusk,
    Firefly,
    Hologram,
    Dew,
    Moon,
    Dawn,
    Own,
}

impl From<KeptTheme> for ThemeChoice {
    fn from(kept: KeptTheme) -> Self {
        let preset = match kept.theme_preset {
            ThemePreset::None => match kept.theme {
                PlainTheme::System => Some(Self::Glow),
                _ => None,
            },
            ThemePreset::Plain => None,
            ThemePreset::Aurora => Some(Self::Aurora),
            ThemePreset::Firefly => Some(Self::Firefly),
            ThemePreset::Hologram => Some(Self::Hologram),
            ThemePreset::Deep => Some(Self::Deep),
            ThemePreset::Dusk => Some(Self::Dusk),
            ThemePreset::Dawn => Some(Self::Dawn),
            ThemePreset::Dew => Some(Self::Dew),
            ThemePreset::Moon => Some(Self::Moon),
            ThemePreset::Own => Some(Self::Own),
        };
        if let Some(preset) = preset
            && KeptTheme::from(preset).theme == kept.theme
        {
            return preset;
        }
        match kept.theme {
            PlainTheme::System => Self::System,
            PlainTheme::Light => Self::Light,
            PlainTheme::Dark => Self::Dark,
            PlainTheme::HighContrast => Self::HighContrast,
        }
    }
}

impl From<ThemeChoice> for KeptTheme {
    fn from(choice: ThemeChoice) -> Self {
        let (theme, theme_preset) = match choice {
            ThemeChoice::System => (PlainTheme::System, ThemePreset::Plain),
            ThemeChoice::Light => (PlainTheme::Light, ThemePreset::None),
            ThemeChoice::Dark => (PlainTheme::Dark, ThemePreset::None),
            ThemeChoice::HighContrast => (PlainTheme::HighContrast, ThemePreset::None),
            ThemeChoice::Glow => (PlainTheme::System, ThemePreset::None),
            ThemeChoice::Aurora => (PlainTheme::Dark, ThemePreset::Aurora),
            ThemeChoice::Firefly => (PlainTheme::Dark, ThemePreset::Firefly),
            ThemeChoice::Hologram => (PlainTheme::Light, ThemePreset::Hologram),
            ThemeChoice::Deep => (PlainTheme::Dark, ThemePreset::Deep),
            ThemeChoice::Dusk => (PlainTheme::Dark, ThemePreset::Dusk),
            ThemeChoice::Dawn => (PlainTheme::Light, ThemePreset::Dawn),
            ThemeChoice::Dew => (PlainTheme::Light, ThemePreset::Dew),
            ThemeChoice::Moon => (PlainTheme::Light, ThemePreset::Moon),
            ThemeChoice::Own => (PlainTheme::System, ThemePreset::Own),
        };
        Self {
            theme,
            theme_preset,
        }
    }
}

impl ThemeChoice {
    /// Every choice.
    pub const ALL: [ThemeChoice; 14] = [
        ThemeChoice::System,
        ThemeChoice::Light,
        ThemeChoice::Dark,
        ThemeChoice::HighContrast,
        ThemeChoice::Glow,
        ThemeChoice::Aurora,
        ThemeChoice::Deep,
        ThemeChoice::Dusk,
        ThemeChoice::Firefly,
        ThemeChoice::Hologram,
        ThemeChoice::Dew,
        ThemeChoice::Moon,
        ThemeChoice::Dawn,
        ThemeChoice::Own,
    ];

    /// Whether it is dark or light as the system's own colors are.
    #[must_use]
    pub fn follows_system(self) -> bool {
        matches!(self, ThemeChoice::System | ThemeChoice::Glow)
    }

    /// Whether 고대비 shows in its place while the system asks for high contrast. 밝게 and 어둡게
    /// are the ones to choose against that.
    #[must_use]
    pub fn heeds_high_contrast(self) -> bool {
        !matches!(self, ThemeChoice::Light | ThemeChoice::Dark)
    }
}

/// How the light behind the panes moves (보기 ▸ 테마 ▸ 빛의 테마): `light_motion = "flowing"`,
/// `"calm"` or `"still"`. A value this version does not know reads as `"flowing"`. The system's own
/// wish for less motion, or to save power, weighs more ([`crate::light::stage`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    /// It sways slowly while the window is used, and tells of the work with streams and rings.
    #[default]
    Flowing,
    /// It moves only when something happens.
    Calm,
    /// It changes at once and never moves.
    Still,
}

impl Motion {
    /// The three, in the order of the menu.
    pub const ALL: [Motion; 3] = [Motion::Flowing, Motion::Calm, Motion::Still];
}

/// How much room the rows and the gaps take (보기 ▸ 테마 ▸ 표시 밀도, THEME-07): `density =
/// "compact"`, `"normal"` or `"roomy"`. It changes the theme's row height and gaps, nothing else
/// (`theme::scaled`); the size of the text is [`FontScale`]'s. A value this version does not know
/// reads as `"normal"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    /// More rows on the screen: the rows and the gaps at four fifths.
    Compact,
    /// The theme's own rows and gaps.
    #[default]
    Normal,
    /// Larger targets: the rows and the gaps at five quarters.
    Roomy,
}

impl Density {
    /// The three, in the order of the menu.
    pub const ALL: [Density; 3] = [Density::Compact, Density::Normal, Density::Roomy];
}

/// How large the text is (보기 ▸ 테마 ▸ 글자 크기, THEME-07): `font_scale = 90`, `100`, `115` or
/// `130`, in percent of the theme's font sizes. It changes the font sizes, nothing else
/// (`theme::scaled`); a row grows with it only where its line of text would not fit. A number
/// this version does not offer reads as `100`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontScale {
    /// 90 %.
    Smaller,
    /// 100 %: the theme's own sizes.
    #[default]
    Normal,
    /// 115 %.
    Larger,
    /// 130 %.
    Largest,
}

impl FontScale {
    /// The four, in the order of the menu.
    pub const ALL: [FontScale; 4] = [
        FontScale::Smaller,
        FontScale::Normal,
        FontScale::Larger,
        FontScale::Largest,
    ];

    /// Its share of the theme's font sizes, in percent (the number of the settings file).
    pub fn percent(self) -> u16 {
        match self {
            FontScale::Smaller => 90,
            FontScale::Normal => 100,
            FontScale::Larger => 115,
            FontScale::Largest => 130,
        }
    }

    /// The scale of `percent`, when it is one of the four.
    pub fn of_percent(percent: i64) -> Option<FontScale> {
        FontScale::ALL
            .into_iter()
            .find(|scale| i64::from(scale.percent()) == percent)
    }
}

impl Serialize for FontScale {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u16(self.percent())
    }
}

impl<'de> Deserialize<'de> for FontScale {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<FontScale, D::Error> {
        let percent = i64::deserialize(deserializer)?;
        FontScale::of_percent(percent).ok_or_else(|| {
            serde::de::Error::custom(format!("{percent} is not 90, 100, 115 or 130"))
        })
    }
}

/// The language the app speaks (I18N-01): `language = "system"`, `"ko"` or `"en"`. The app reads
/// it as it starts (`i18n::start_language`), and 보기 ▸ 테마 changes it at once (`i18n::switch`).
/// A value this version does not know reads as `"system"`, and is no reason to set the file
/// aside.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LanguageChoice {
    /// The system's language: Korean on a Korean system, else English.
    #[default]
    System,
    /// 한국어.
    Ko,
    /// English.
    En,
}

/// How the windows write dates and sizes (보기 ▸ 설정 ▸ 날짜와 크기, I18N-03): the table `format` of the
/// file. Numbers are always written as the system does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct FormatSettings {
    #[serde(deserialize_with = "or_default")]
    pub dates: DateStyle,
    #[serde(deserialize_with = "or_default")]
    pub sizes: SizeStyle,
}

/// How a date and a time are written: `"system"` or `"iso"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DateStyle {
    /// As the system writes its short dates and times; where it does not say, as [`DateStyle::Iso`].
    #[default]
    System,
    /// `2026-12-24 15:05`.
    Iso,
}

/// The units of a size: `"kb"`, `"kib"` or `"decimal"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SizeStyle {
    /// `KB` of 1024 bytes, as Windows' own File Explorer counts.
    Kb,
    /// The same, called `KiB`.
    Kib,
    /// `KB` of 1000 bytes, as the Finder counts.
    Decimal,
}

impl Default for SizeStyle {
    /// As the system's own file manager counts.
    fn default() -> SizeStyle {
        if cfg!(target_os = "macos") {
            SizeStyle::Decimal
        } else {
            SizeStyle::Kb
        }
    }
}

/// What the column of the sizes has for folders (폴더 크기 ▸ of the menu of the columns, META-06): the table
/// `sizes` of the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizeSettings {
    /// Where the folders of a list are counted by themselves.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub auto: AutoSizes,
    /// Whether a bar below each size shows how large the item is beside the others. `None`: as the theme has
    /// it, which is on unless the theme has a trail that says the same.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub bars: Option<bool>,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// Where folders are counted without being asked to: `"local"`, `"everywhere"` or `"off"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoSizes {
    /// On the disks of this machine.
    #[default]
    Local,
    /// On servers and the like too.
    Everywhere,
    /// Nowhere.
    Off,
}

/// What a drop does when no modifier key says (보기 ▸ 설정 ▸ 끌어 놓기, DND-02).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DragDefault {
    /// Move the items.
    #[default]
    Move,
    /// Copy them.
    Copy,
    /// As the system's file manager does: move them within a drive, copy them to another.
    System,
    /// Ask with a menu where they are dropped (놓을 때 묻기).
    Ask,
}

/// What a copy or a move does when one of its items fails (보기 ▸ 설정 ▸ 복사와 이동 ▸ 복사·이동 오류는 파일마다
/// 묻기, XFER-09): `on_error = "continue"` or `"ask"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnError {
    /// Carry on with the other items, and list the failed ones at the end, where they can be
    /// tried again.
    #[default]
    Continue,
    /// Stop at the item and ask: try it again, leave it out, or stop the job.
    Ask,
}

impl OnError {
    /// The error policy a transfer runs under.
    pub fn policy(self) -> rf_jobs::ErrorPolicy {
        match self {
            OnError::Continue => rf_jobs::ErrorPolicy::Continue,
            OnError::Ask => rf_jobs::ErrorPolicy::Ask,
        }
    }
}

/// Where the destination picker starts when it opens (보기 ▸ 설정 ▸ 복사와 이동 ▸ 복사·이동 창을 최근 위치의 첫
/// 폴더로 열기, PICK-05): `pick_start = "opposite"` or `"last"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PickStart {
    /// The folder of the other pane, the first of the quick targets.
    #[default]
    Opposite,
    /// The folder a copy or a move was sent to last, when it can take the items; else the
    /// other pane's.
    Last,
}

/// How the text of the filter box is taken (its menu, FIND-01): `filter_by = "wildcards"`,
/// `"text"` or `"regex"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterBy {
    /// `*` and `?` stand for other characters and `;` goes between patterns; a text without
    /// `*` and `?` is found anywhere in a name.
    #[default]
    Wildcards,
    /// The text as it is, found anywhere in a name.
    Text,
    /// A regular expression, found anywhere in a name.
    Regex,
}

impl FilterBy {
    /// How the pattern of the filter is written.
    pub fn syntax(self) -> PatternSyntax {
        match self {
            FilterBy::Wildcards => PatternSyntax::Loose,
            FilterBy::Text => PatternSyntax::Text,
            FilterBy::Regex => PatternSyntax::Regex,
        }
    }
}

/// Where a folder that another program asks the app to open goes (보기 ▸ 설정 ▸ 밖에서 연 폴더,
/// WINX-05): a second start of the app with a folder, or the launcher. `open_in = "tab"`,
/// `"window"` or `"pane"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenIn {
    /// A new tab in the active pane of the window active last.
    #[default]
    Tab,
    /// A new window, as 새 창 opens one.
    Window,
    /// The tab the active pane shows goes there.
    Pane,
}

/// How archives open and what shows of them (보기 ▸ 설정 ▸ 압축 파일, ARC-01): the table `archives`
/// of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchiveSettings {
    /// An archive opens as a folder in its pane; else in its own app, as any other file.
    #[serde(deserialize_with = "or_true")]
    pub open_here: bool,
    /// What macOS adds for itself does not show.
    #[serde(deserialize_with = "or_true")]
    pub hide_mac_files: bool,
    /// Names whose letters are kept in pieces show whole.
    #[serde(deserialize_with = "composed_or_default")]
    pub compose_names: bool,
    /// What the last archive was made as, and how small (ARC-03): the next one is, too.
    #[serde(deserialize_with = "or_default")]
    pub pack_format: PackFormat,
    #[serde(deserialize_with = "or_default")]
    pub pack_strength: Strength,
}

impl Default for ArchiveSettings {
    fn default() -> ArchiveSettings {
        let rf_archive::Options {
            hide_mac_files,
            compose_names,
        } = rf_archive::Options::default();
        ArchiveSettings {
            open_here: true,
            hide_mac_files,
            compose_names,
            pack_format: PackFormat::default(),
            pack_strength: Strength::default(),
        }
    }
}

impl ArchiveSettings {
    /// What of them the listings of archives follow.
    pub fn options(self) -> rf_archive::Options {
        rf_archive::Options {
            hide_mac_files: self.hide_mac_files,
            compose_names: self.compose_names,
        }
    }
}

/// The lists of rules of 이름 바꾸기 for many items (REN-06): the table `rename` of the file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RenameTable", into = "RenameTable")]
pub struct RenameSettings {
    /// The rules that gave names last.
    pub last: Vec<Rule>,
    /// Those the user keeps by name, in the order they were kept.
    pub presets: Vec<Preset>,
    /// Those of a newer version, which this one cannot follow: they go back into the file as they were.
    unread: Vec<Unread>,
}

impl RenameSettings {
    pub fn new(last: Vec<Rule>, presets: Vec<Preset>) -> RenameSettings {
        RenameSettings {
            last,
            presets,
            unread: Vec::new(),
        }
    }

    /// No more lists are kept.
    pub fn is_full(&self) -> bool {
        self.presets.len() + self.unread.len() >= MAX_PRESETS
    }
}

/// A list of rules as the file has it. Two are the same when they are written the same way.
#[derive(Clone, Debug)]
struct Unread(toml::Table);

impl PartialEq for Unread {
    fn eq(&self, other: &Unread) -> bool {
        self.0.to_string() == other.0.to_string()
    }
}

impl Eq for Unread {}

/// [`RenameSettings`] in the file.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct RenameTable {
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "or_default")]
    last: Vec<Rule>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "or_default")]
    presets: Vec<toml::Value>,
}

impl From<RenameTable> for RenameSettings {
    /// A list with a rule of a newer version is not read in part, as the rest of its rules would do
    /// something else.
    fn from(table: RenameTable) -> RenameSettings {
        let mut settings = RenameSettings::new(table.last, Vec::new());
        for list in table.presets {
            let toml::Value::Table(list) = list else {
                continue;
            };
            let name = list.get("name").and_then(toml::Value::as_str);
            if settings.is_full() || name.is_none_or(|name| name.trim().is_empty()) {
                continue;
            }
            match list.clone().try_into::<Preset>() {
                Ok(preset) if preset.rules.len() <= MAX_RULES => {
                    let others = &mut settings.presets;
                    if others.iter().all(|other| other.name != preset.name) {
                        others.push(preset);
                    }
                }
                _ => settings.unread.push(Unread(list)),
            }
        }
        settings
    }
}

impl From<RenameSettings> for RenameTable {
    fn from(settings: RenameSettings) -> RenameTable {
        let read = settings.presets.into_iter();
        let read = read.filter_map(|preset| toml::Value::try_from(preset).ok());
        let unread = settings.unread.into_iter();
        let unread = unread.map(|list| toml::Value::Table(list.0));
        RenameTable {
            last: settings.last,
            presets: read.chain(unread).collect(),
        }
    }
}

/// A list of rules with a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub rules: Vec<Rule>,
}

/// How long each photo of a slideshow shows, in seconds, as 보기 ▸ 설정 ▸ 사진 offers it.
pub const SLIDESHOW_TIMES: [u16; 3] = [3, 5, 10];

/// Which copies and moves are read back and compared with their sources (보기 ▸ 설정 ▸ 복사와 이동 ▸
/// 복사한 뒤 확인, XFER-08): `verify = "moves"`, `"always"` or `"never"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verified {
    /// The moves, which delete their sources. One within a volume copies nothing and has nothing to
    /// compare.
    #[default]
    Moves,
    Always,
    Never,
}

/// What they are compared by: `verify_with = "xxh3"`, `"blake3"` or `"sha256"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifyWith {
    #[default]
    Xxh3,
    Blake3,
    Sha256,
}

/// Whether the lists mark split names when the user has not said (I18N-04): but on macOS, where nearly
/// every Hangul name is split and none is in the way.
pub const MARKS_SPLIT_NAMES: bool = !cfg!(target_os = "macos");

/// How copies and moves are done (보기 ▸ 설정 ▸ 복사와 이동): the table `transfers` of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TransferSettings {
    #[serde(deserialize_with = "or_default")]
    pub verify: Verified,
    #[serde(deserialize_with = "or_default")]
    pub verify_with: VerifyWith,
    /// Which long jobs run at the same time (XFER-02): `"auto"`, `"together"` or `"in-order"`.
    #[serde(deserialize_with = "or_default")]
    pub scheduling: Scheduling,
    /// A copy to a disk of Windows joins the letters of split names (I18N-04).
    #[serde(deserialize_with = "joined_or_default")]
    pub compose_names: bool,
}

impl Default for TransferSettings {
    /// Names are joined on macOS alone. Its own disks take both forms of a name for one, so that
    /// nothing there tells the user that the other system will not; elsewhere they are two names,
    /// and none is changed unasked.
    fn default() -> TransferSettings {
        TransferSettings {
            verify: Verified::default(),
            verify_with: VerifyWith::default(),
            scheduling: Scheduling::default(),
            compose_names: cfg!(target_os = "macos"),
        }
    }
}

impl TransferSettings {
    /// How a transfer of `mode` is checked.
    pub fn verify(self, mode: TransferMode) -> Verify {
        match (self.verify, mode) {
            (Verified::Never, _) | (Verified::Moves, TransferMode::Copy) => Verify::No,
            (Verified::Always, _) | (Verified::Moves, TransferMode::Move) => match self.verify_with
            {
                VerifyWith::Xxh3 => Verify::Xxh3,
                VerifyWith::Blake3 => Verify::Blake3,
                VerifyWith::Sha256 => Verify::Sha256,
            },
        }
    }
}

/// What the photo viewer does (보기 ▸ 설정 ▸ 사진, VIEW-04): the table `photos` of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoSettings {
    /// 열기 of a picture shows it in the viewer; else in its own app, as any other file.
    #[serde(deserialize_with = "or_default")]
    pub on_open: bool,
    /// How long each photo of the slideshow shows, in seconds: one of [`SLIDESHOW_TIMES`].
    #[serde(deserialize_with = "slideshow_or_default")]
    pub slideshow: u16,
}

impl Default for PhotoSettings {
    fn default() -> PhotoSettings {
        PhotoSettings {
            on_open: false,
            slideshow: 5,
        }
    }
}

/// What the preview panel and quick look play a sound or a video with (VIEW-03): the table `media`
/// of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaSettings {
    /// How loud, in percent of what the system plays at.
    #[serde(deserialize_with = "volume_or_default")]
    pub volume: u8,
    #[serde(deserialize_with = "or_default")]
    pub muted: bool,
}

impl Default for MediaSettings {
    fn default() -> MediaSettings {
        MediaSettings {
            volume: 100,
            muted: false,
        }
    }
}

/// How large the text viewer can show its text, in percent of the app's.
pub const TEXT_ZOOMS: std::ops::RangeInclusive<u16> = 50..=300;

/// What the text viewer does (VIEW-06): the table `text` of the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextSettings {
    /// A line longer than the window goes on in the next one; else it goes on past its edge.
    #[serde(deserialize_with = "wrap_or_default")]
    pub wrap: bool,
    /// How large its text is, in percent of the app's: one of [`TEXT_ZOOMS`].
    #[serde(deserialize_with = "text_zoom_or_default")]
    pub zoom: u16,
}

impl Default for TextSettings {
    fn default() -> TextSettings {
        TextSettings {
            wrap: true,
            zoom: 100,
        }
    }
}

/// How large the PDF viewer shows its pages: `"width"`, `"page"`, or in percent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfZoom {
    /// As wide as the window.
    #[default]
    Width,
    /// The whole page.
    Page,
    /// One of [`PDF_ZOOMS`].
    Percent(u16),
}

pub const PDF_ZOOMS: std::ops::RangeInclusive<u16> = 10..=800;

impl Serialize for PdfZoom {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            PdfZoom::Width => serializer.serialize_str("width"),
            PdfZoom::Page => serializer.serialize_str("page"),
            PdfZoom::Percent(percent) => serializer.serialize_u16(*percent),
        }
    }
}

impl<'de> Deserialize<'de> for PdfZoom {
    /// A value this version cannot read is the usual one.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<PdfZoom, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        let percent = value.as_integer().and_then(|zoom| u16::try_from(zoom).ok());
        let percent = percent.filter(|percent| PDF_ZOOMS.contains(percent));
        Ok(match (value.as_str(), percent) {
            (Some("page"), _) => PdfZoom::Page,
            (_, Some(percent)) => PdfZoom::Percent(percent),
            _ => PdfZoom::Width,
        })
    }
}

/// What the PDF viewer does (VIEW-05): the table `pdf` of the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfSettings {
    pub zoom: PdfZoom,
    /// Two pages show beside each other, as in a book.
    #[serde(deserialize_with = "or_default")]
    pub two_pages: bool,
    /// The outline, or the small pages, show beside the pages.
    #[serde(deserialize_with = "or_default")]
    pub side: bool,
}

/// The modifier key that, held while a folder opens, sends that folder to File Explorer this
/// once (WINX-08), as the launcher reads it from the registered command line (`--escape`):
/// `escape_key = "shift"`, `"ctrl"`, `"alt"` or `"none"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EscapeKey {
    #[default]
    Shift,
    Ctrl,
    Alt,
    /// No key: every folder opens in the app.
    None,
}

impl EscapeKey {
    /// The word of the launcher's `--escape` for this key, which is also its name in the file.
    pub fn arg(self) -> &'static str {
        match self {
            Self::Shift => "shift",
            Self::Ctrl => "ctrl",
            Self::Alt => "alt",
            Self::None => "none",
        }
    }
}

/// What Win+E opens once the app stands in for File Explorer (WINX-07; its setting shows on
/// Windows only, with Task 4): `win_e_opens = "home"`, `"this-pc"` or `"last"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WinEOpens {
    /// The home folder.
    #[default]
    Home,
    /// 내 PC.
    ThisPc,
    /// The folder the active pane showed last.
    Last,
}

/// The folder tree's mode as stored (`[layout] tree`, LAY-03): `"shared"`, `"per-pane"` or
/// `"hidden"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TreeSetting {
    /// One tree that follows the active pane.
    #[default]
    Shared,
    /// A tree beside each pane.
    PerPane,
    /// No tree, no sidebar.
    Hidden,
}

impl TreeSetting {
    /// The mode of the layout these settings keep.
    pub fn mode(self) -> TreeMode {
        match self {
            TreeSetting::Shared => TreeMode::Shared,
            TreeSetting::PerPane => TreeMode::PerPane,
            TreeSetting::Hidden => TreeMode::Hidden,
        }
    }

    /// The setting that keeps `mode`.
    pub fn of(mode: TreeMode) -> TreeSetting {
        match mode {
            TreeMode::Shared => TreeSetting::Shared,
            TreeMode::PerPane => TreeSetting::PerPane,
            TreeMode::Hidden => TreeSetting::Hidden,
        }
    }
}

/// The tabs of one pane, as stored.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneSettings {
    /// The folders of the tabs, in the order of the tab bar, as `VPath::to_uri`.
    #[serde(deserialize_with = "or_default")]
    pub tabs: Vec<String>,
    /// The position of the tab that shows.
    #[serde(deserialize_with = "or_default")]
    pub active: usize,
    /// The folders of the pinned tabs, in the order of the tab bar, as `VPath::to_uri`: each
    /// pins the first tab of `tabs` at that folder that it does not pin yet. Pins are kept by
    /// folder, not by position: a version that knows nothing of them (the first demo) keeps
    /// this key as it is while it writes `tabs` anew, which must not move a pin to another tab.
    /// Not written when no tab is pinned.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "or_default")]
    pub pinned: Vec<String>,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// `flags`, one for each tab, without the ones after the last `true`: none at all when no tab
/// is pinned, as [`SessionPane::pinned`] keeps them.
pub fn pinned_flags(flags: impl IntoIterator<Item = bool>) -> Vec<bool> {
    let mut flags: Vec<bool> = flags.into_iter().collect();
    let kept = flags
        .iter()
        .rposition(|&pinned| pinned)
        .map_or(0, |last| last + 1);
    flags.truncate(kept);
    flags
}

/// The window's layout, as stored (`[layout]`). Each key the file lacks, or whose value this
/// version cannot read, takes its default: two panes side by side, split evenly, the shared tree
/// shown, the preview panel not, the job panel under the panes, and the toolbar. So the names
/// say what differs from that default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each key is a separate choice of the layout, kept as the file has it"
)]
pub struct LayoutSettings {
    /// One pane rather than two.
    #[serde(deserialize_with = "or_default")]
    pub single_pane: bool,
    /// The panes one above the other rather than side by side.
    #[serde(deserialize_with = "or_default")]
    pub stacked: bool,
    /// The first pane's share of the room, from 0.1 to 0.9 (one outside is taken to the
    /// nearer end); `None` for an even split.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub split: Option<f64>,
    /// The folder tree (LAY-03): `"shared"`, `"per-pane"` or `"hidden"`. A file of version 1
    /// or older says `hide_tree` instead, which [`migrate`] turns into this; one that has
    /// neither, or a value this version cannot read, shows the shared tree.
    #[serde(deserialize_with = "or_default")]
    pub tree: TreeSetting,
    /// The preview panel shows.
    #[serde(deserialize_with = "or_default")]
    pub preview: bool,
    /// The job panel shows in a window of its own rather than under the panes (LAY-09). A file
    /// without the key (0.4.0 and before) shows it under the panes; not written while it is
    /// there.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub jobs_window: bool,
    /// No toolbar (LAY-10); the panes keep their path rows. A file without the key (0.4.0 and
    /// before) shows it; not written while it shows.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub hide_toolbar: bool,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl LayoutSettings {
    /// The layout these settings say.
    pub fn layout(&self) -> Layout {
        let mut layout = Layout::default();
        layout.dual = !self.single_pane;
        layout.stacked = self.stacked;
        layout.tree = self.tree.mode();
        layout.preview = self.preview;
        layout.jobs_window = self.jobs_window;
        layout.toolbar = !self.hide_toolbar;
        if let Some(split) = self.split {
            layout.set_share(split);
        }
        layout
    }

    /// Takes `layout` in, keeping the keys of a newer version.
    pub fn set(&mut self, layout: Layout) {
        self.single_pane = !layout.dual;
        self.stacked = layout.stacked;
        self.split = Some(f64::from(layout.thousandths()) / 1000.0);
        self.tree = TreeSetting::of(layout.tree);
        self.preview = layout.preview;
        self.jobs_window = layout.jobs_window;
        self.hide_toolbar = !layout.toolbar;
    }
}

/// Everything `settings.toml` holds. A key the file lacks, or whose value this version cannot
/// read, takes its default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each key is a separate choice of the user's, kept as the file has it"
)]
pub struct Settings {
    /// The version of the file these settings were read from, brought up to
    /// [`SETTINGS_VERSION`] by [`migrate`] when it was older (0 for a file without the key
    /// before that), and as it was when it is newer. Saved as the greater of this and
    /// [`SETTINGS_VERSION`].
    #[serde(default = "no_version", deserialize_with = "version_or_zero")]
    pub version: u32,
    /// Two keys of the file, `theme` and `theme_preset`.
    #[serde(flatten)]
    pub theme: ThemeChoice,
    /// How the light of a theme moves (THEME-02). Not written while it is the default.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub light_motion: Motion,
    /// Whether 밝게 and 어둡게 take the system's accent color (THEME-06). Not written while they do
    /// not.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub follow_accent: bool,
    /// The rows' and the gaps' room (THEME-07). A file without the key (0.4.0 and before), or
    /// with a value this version cannot read, is normal; not written while it is.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub density: Density,
    /// The text's size (THEME-07). A file without the key, or with a number this version does
    /// not offer, is 100 %; not written while it is.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub font_scale: FontScale,
    /// The language the app speaks from its next start (I18N-01). A file without the key
    /// (0.4.0 and before), or with a value this version cannot read, follows the system's; not
    /// written while it does.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub language: LanguageChoice,
    /// How dates and sizes are written (I18N-03). A file without the table (0.11.0 and before), or with
    /// values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub format: FormatSettings,
    /// Which folders are counted by themselves, and whether bars show (META-06). A file without the table
    /// (0.14.1 and before), or with values this version cannot read, has the defaults; not written while
    /// they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub sizes: SizeSettings,
    /// What the person chose about the services of AI (AI-01). A file without the table (0.14.1 and
    /// before) has them off. Each value is read for itself ([`AiSettings`]); not written while nothing
    /// was chosen.
    #[serde(
        skip_serializing_if = "AiSettings::is_empty",
        deserialize_with = "or_default"
    )]
    pub ai: AiSettings,
    /// The window of [`Settings::windows`] that was active last (LAY-07), by its place in the
    /// list: the one that shows in front at the next start, which a folder the app is asked to
    /// open shows in. Not written while it is the first.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub active_window: usize,
    /// Where the job panel's own window was, and its size (LAY-09), when it last had a place
    /// of its own; `None` until it first moves or is resized. A file without the key (0.5.0
    /// and before), or with a value this version cannot read, opens that window where the
    /// system puts a new one, at its own size. A key added beside the others: the version stays.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub job_window: Option<WindowPlace>,
    /// Where the photo viewer's window was, and its size (VIEW-04), as `job_window` keeps the job
    /// panel's.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub photo_window: Option<WindowPlace>,
    /// Those of the text viewer's window (VIEW-06).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub text_window: Option<WindowPlace>,
    /// Those of the PDF viewer's window (VIEW-05).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub pdf_window: Option<WindowPlace>,
    /// Those of the window that compares two folders (SYNC-01).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub compare_window: Option<WindowPlace>,
    /// Those of the window that finds duplicate files (DUP-02).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub dups_window: Option<WindowPlace>,
    /// Where the window that shows what takes the room of a disk was last; absent in a file from a
    /// version without it.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub usage_window: Option<WindowPlace>,
    /// The destination picker's recent targets, the last one chosen first, as `VPath::to_uri`.
    #[serde(deserialize_with = "or_default")]
    pub recent_targets: Vec<String>,
    /// What a drop does when no modifier key says (DND-02).
    #[serde(deserialize_with = "or_default")]
    pub drag_default: DragDefault,
    /// A move made by a drag offers its undo in a toast once it is done (DND-07); on unless the
    /// file says `false`.
    #[serde(deserialize_with = "or_true")]
    pub move_undo_toast: bool,
    /// A right click shows Windows' own menu of the items rather than the app's (OPS-05); only
    /// Windows has one.
    #[serde(deserialize_with = "or_default")]
    pub system_menu_first: bool,
    /// The icon views show the files' thumbnails (VIEW-09); on unless the file says `false`.
    #[serde(deserialize_with = "or_true")]
    pub show_thumbnails: bool,
    /// The items show the icons that the system has for them (THEME-08); on unless the file says
    /// `false`.
    #[serde(deserialize_with = "or_true")]
    pub system_icons: bool,
    /// A left press held on a row (or on the empty part of the list) opens its menu (PICK-02);
    /// on unless the file says `false`.
    #[serde(deserialize_with = "or_true")]
    pub long_press: bool,
    /// How long that press is held, in milliseconds: [`LONG_PRESS_MIN_MS`] to
    /// [`LONG_PRESS_MAX_MS`], [`LONG_PRESS_DEFAULT_MS`] where the file has no whole number. A
    /// number outside the range is brought into it.
    #[serde(deserialize_with = "long_press_ms_or_default")]
    pub long_press_ms: u16,
    /// The rows of 자세히, 목록 and 아이콘 start with a checkbox that selects them (NAV-15).
    #[serde(deserialize_with = "or_default")]
    pub checkbox_select: bool,
    /// The lists mark a name whose letters are split (I18N-04): [`MARKS_SPLIT_NAMES`] in a file
    /// without the key (0.11.0 and before) or with a value this version cannot read; not written
    /// while it is that.
    #[serde(
        skip_serializing_if = "is_usual_mark",
        deserialize_with = "mark_or_default"
    )]
    pub mark_split_names: bool,
    /// How the filter box takes its text (FIND-01): wildcards unless the file says `"text"` or
    /// `"regex"`. A file without the key (0.8.0 and before), or with a value this version cannot
    /// read, takes wildcards; not written while it does. A key added beside the others: the
    /// version stays.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub filter_by: FilterBy,
    /// Which rows the flat view has (FIND-06): the files alone unless the file says `"all"` or
    /// `"by-folder"`; read and written as `filter_by` is.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub flat_view: Flat,
    /// What a copy or a move does when one of its items fails (XFER-09): it carries on unless
    /// the file says `"ask"`. A file without the key (0.4.0 and before), or with a value this
    /// version cannot read, carries on.
    #[serde(deserialize_with = "or_default")]
    pub on_error: OnError,
    /// Where the destination picker starts (PICK-05): the other pane's folder unless the file
    /// says `"last"`. A file without the key (0.4.0 and before), or with a value this version
    /// cannot read, starts there.
    #[serde(deserialize_with = "or_default")]
    pub pick_start: PickStart,
    /// Where a folder another program asks the app to open goes (WINX-05): a new tab unless the
    /// file says `"window"` or `"pane"`. A file without the key (0.6.0 and before), or with a
    /// value this version cannot read, opens a tab; not written while it does. A key added
    /// beside the others: the version stays.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub open_in: OpenIn,
    /// How archives open and what shows of them (ARC-01). A file without the table (0.9.0 and
    /// before), or with values this version cannot read, has the defaults; not written while they
    /// are. A key added beside the others: the version stays.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub archives: ArchiveSettings,
    /// How copies and moves are done (XFER-02, XFER-08). A file without the table (0.11.0 and before),
    /// or with values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub transfers: TransferSettings,
    /// The lists of rules of 이름 바꾸기 for many items (REN-06). A file without the table (0.11.0 and
    /// before) has none; not written while there is none.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub rename: RenameSettings,
    /// What the photo viewer does (VIEW-04). A file without the table (0.10.0 and before), or
    /// with values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub photos: PhotoSettings,
    /// How the text viewer shows a file (VIEW-06). A file without the table (0.11.0 and before),
    /// or with values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub text: TextSettings,
    /// How the PDF viewer shows a file (VIEW-05). A file without the table (0.11.0 and before), or
    /// with values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub pdf: PdfSettings,
    /// How loud a sound or a video plays (VIEW-03). A file without the table (0.11.0 and before),
    /// or with values this version cannot read, has the defaults; not written while they are.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub media: MediaSettings,
    /// What Win+E opens (WINX-07): home unless the file says `"this-pc"` or `"last"`. A file
    /// without the key, or with a value this version cannot read, opens home; not written while
    /// it does.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub win_e_opens: WinEOpens,
    /// The app opens folders in File Explorer's place (WINX-01, Windows only): off unless the
    /// file says `true`. The registry holds it (`crate::winx`, through the ledger); this says
    /// that it should, and is saved only once the ledger has it. Not written while off.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub replace_explorer: bool,
    /// Win+E opens the app too, while it stands in for File Explorer (WINX-07): off unless the
    /// file says `true`. Not written while off.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub win_e: bool,
    /// The key that, held, sends a folder to File Explorer this once (WINX-08): Shift unless
    /// the file says `"ctrl"`, `"alt"` or `"none"`. A value this version cannot read is Shift.
    /// Not written while it is Shift.
    #[serde(skip_serializing_if = "is_default", deserialize_with = "or_default")]
    pub escape_key: EscapeKey,
    /// The app starts at sign-in and waits behind its tray icon, where its last window hides as
    /// it closes (WINX-04 and MACX-06, not on Linux): off unless the file says `true`. The user's
    /// `Run` key, or a launch agent on macOS, holds the start (`crate::resident`, through the
    /// ledger); this says that it should, and is saved only once the ledger has it. Not written
    /// while off.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub resident: bool,
    /// The app is the file viewer of macOS, where the other programs show files (MACX-01): off
    /// unless the file says `true`. The global preference `NSFileViewer` holds it
    /// (`crate::viewer`, through the ledger); this says that it should, and is saved only once the
    /// ledger has it. Not written while off.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub file_viewer: bool,
    /// The app looks for a newer version once a day, a little after the start (보기 ▸ 설정 ▸
    /// 업데이트 ▸ 자동으로 확인): on unless the file says `false`. Not written while on, so a
    /// 0.6.0 file saves as it did. A key added beside the others: the version stays.
    #[serde(skip_serializing_if = "is_true", deserialize_with = "or_true")]
    pub check_updates: bool,
    /// The favorites the user keeps under "즐겨찾기" in the sidebar, in order (NAV-05). None until
    /// the user first edits the list (add, remove, rename, reorder): the sidebar then shows the
    /// system's well-known folders, and the first edit makes that list the user's own and keeps
    /// it here. Read as a list: an entry that is no table, or has no folder, is left out. Not
    /// written when there is none.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "favorites_or_default"
    )]
    pub favorites: Vec<Favorite>,
    /// The user emptied the list of favorites: it stays empty rather than showing the system's
    /// folders again.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub favorites_emptied: bool,
    /// The folders visited last, the latest first, at most ten and none twice, as
    /// `VPath::to_uri`: the sidebar's group "최근 폴더".
    #[serde(deserialize_with = "or_default")]
    pub recent_folders: Vec<String>,
    /// The group "최근 폴더" is folded; a file without the key shows it open.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub recent_folded: bool,
    /// So are the labels and tags under "라벨과 태그"; a file without the key shows them.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub labels_folded: bool,
    /// The main windows open as the app last ended (LAY-07), in the order they opened: each
    /// one's own place, tabs and layout. None until the first save, and in a file of version 2
    /// or older until [`migrate`] makes its one window the first: the app then opens one window
    /// at the defaults ([`Settings::window_list`]). Read as a list: an entry that is no table is
    /// left out. Not written when there is none.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "windows_or_default"
    )]
    pub windows: Vec<WindowSession>,
    /// The views remembered per folder, the one used longest ago first ([`Settings::views`]).
    /// Read as a list: an entry that is no table is left out. Not written when there is none.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "folder_views_or_default"
    )]
    pub folder_views: Vec<FolderViewSettings>,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            version: SETTINGS_VERSION,
            theme: ThemeChoice::default(),
            light_motion: Motion::default(),
            follow_accent: false,
            density: Density::default(),
            font_scale: FontScale::default(),
            language: LanguageChoice::default(),
            format: FormatSettings::default(),
            sizes: SizeSettings::default(),
            ai: AiSettings::default(),
            active_window: 0,
            job_window: None,
            photo_window: None,
            text_window: None,
            pdf_window: None,
            compare_window: None,
            dups_window: None,
            usage_window: None,
            recent_targets: Vec::new(),
            drag_default: DragDefault::default(),
            move_undo_toast: true,
            system_menu_first: false,
            show_thumbnails: true,
            system_icons: true,
            long_press: true,
            long_press_ms: LONG_PRESS_DEFAULT_MS,
            checkbox_select: false,
            mark_split_names: MARKS_SPLIT_NAMES,
            filter_by: FilterBy::default(),
            flat_view: Flat::default(),
            on_error: OnError::default(),
            pick_start: PickStart::default(),
            open_in: OpenIn::default(),
            archives: ArchiveSettings::default(),
            transfers: TransferSettings::default(),
            rename: RenameSettings::default(),
            photos: PhotoSettings::default(),
            text: TextSettings::default(),
            pdf: PdfSettings::default(),
            media: MediaSettings::default(),
            win_e_opens: WinEOpens::default(),
            replace_explorer: false,
            win_e: false,
            escape_key: EscapeKey::default(),
            resident: false,
            file_viewer: false,
            check_updates: true,
            favorites: Vec::new(),
            favorites_emptied: false,
            recent_folders: Vec::new(),
            recent_folded: false,
            labels_folded: false,
            windows: Vec::new(),
            folder_views: Vec::new(),
            extra: toml::Table::new(),
        }
    }
}

/// One main window as `settings.toml` keeps it (`[[windows]]`, LAY-07): what is its own and not
/// the other windows'. A key the entry lacks, or whose value this version cannot read, takes its
/// default.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSession {
    /// The window's last size in logical pixels (width, height), when it was neither maximized
    /// nor full screen; `None` until the first save.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub window: Option<(u32, u32)>,
    /// The window's last place: its outer top left corner on the desktop in physical pixels,
    /// when it was neither maximized, full screen nor minimized; `None` until the first save,
    /// and where the window system does not tell it (Wayland), which then keeps the one before.
    /// A file without the key (0.4.0 and before) opens where the system puts a window.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub window_at: Option<(i32, i32)>,
    /// The window was maximized when the app last ended; `window` and `window_at` are where it
    /// goes back to. Not written while it is not.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub maximized: bool,
    /// The pane with the keyboard: 0 left, 1 right.
    #[serde(deserialize_with = "or_default")]
    pub active_pane: usize,
    #[serde(deserialize_with = "or_default")]
    pub show_hidden: bool,
    /// The names of files show no extensions (NAV-11); a file without the key shows them.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub hide_extensions: bool,
    /// How the window lays out its panes and side panels.
    #[serde(deserialize_with = "or_default")]
    pub layout: LayoutSettings,
    /// The left pane, then the right one. Read as a list: a missing pane is an empty one, and
    /// a pane past the second (a newer version's) is kept as it is.
    #[serde(deserialize_with = "panes_or_default")]
    pub panes: Vec<PaneSettings>,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// Where a window other than the main one was, as `settings.toml` keeps it (`job_window`,
/// LAY-09): its outer top left corner on the desktop in physical pixels (`x`, `y`: none where
/// the window system does not tell it, as on Wayland) and its size in logical pixels (`width`,
/// `height`). A key the table lacks, or whose value this version cannot read, is none (a size
/// of 0); a corner needs both of its keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPlace {
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub x: Option<i32>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub y: Option<i32>,
    #[serde(deserialize_with = "or_default")]
    pub width: u32,
    #[serde(deserialize_with = "or_default")]
    pub height: u32,
}

impl WindowPlace {
    /// The place of a window of `size` (logical) whose outer corner is at `corner` (physical,
    /// `None` where it is not known).
    pub fn new(corner: Option<(i32, i32)>, size: (u32, u32)) -> WindowPlace {
        WindowPlace {
            x: corner.map(|(x, _)| x),
            y: corner.map(|(_, y)| y),
            width: size.0,
            height: size.1,
        }
    }

    /// The window's outer corner, when both of its keys are there.
    pub fn corner(&self) -> Option<(i32, i32)> {
        self.x.zip(self.y)
    }

    /// The place of a window that was at `place`, if it ever had one: a corner without a size is
    /// no place, for the window has a size wherever it is. Never maximized: such a window opens at
    /// a size of its own.
    fn of(place: Option<WindowPlace>, least: (u32, u32)) -> SavedPlace {
        let place = place.unwrap_or_default();
        let size = place.size(least);
        SavedPlace {
            position: size.and(place.corner()),
            size,
            maximized: false,
        }
    }

    /// The window's size, kept between `least` and [`MAX_WINDOW`]; `None` without one (a
    /// width or a height of 0).
    pub fn size(&self, least: (u32, u32)) -> Option<(u32, u32)> {
        (self.width > 0 && self.height > 0).then(|| {
            (
                self.width.clamp(least.0, MAX_WINDOW.0),
                self.height.clamp(least.1, MAX_WINDOW.1),
            )
        })
    }
}

/// One favorite the user keeps in the sidebar: the name its row shows and its folder. A key the
/// entry lacks, or whose value this version cannot read, is empty; an entry without a folder is
/// left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Favorite {
    /// The name the row shows.
    #[serde(deserialize_with = "or_default")]
    pub name: String,
    /// The folder, as `VPath::to_uri`.
    #[serde(deserialize_with = "or_default")]
    pub path: String,
}

impl Favorite {
    /// The favorite that shows `name` and opens `folder`.
    pub fn new(name: impl Into<String>, folder: &VPath) -> Favorite {
        Favorite {
            name: name.into(),
            path: folder.to_uri(),
        }
    }

    /// The folder it opens; `None` when the file's text names none this version can read.
    pub fn folder(&self) -> Option<VPath> {
        VPath::parse(&self.path).ok()
    }
}

/// One folder's view, as stored (an entry of `[[folder_views]]`). Each key the entry lacks, or
/// whose value this version cannot read, takes its default, and the defaults are not written:
/// 자세히 with the default columns, by name ascending, folders first, for the folder alone.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each key is a separate choice of the view, kept as the file has it"
)]
pub struct FolderViewSettings {
    /// The folder, as `VPath::to_uri`.
    #[serde(deserialize_with = "or_default")]
    pub folder: String,
    /// The view mode: `list`, `small-icons`, `medium-icons`, `large-icons`,
    /// `extra-large-icons`, `thumbnails`, `tiles`, or 자세히 (`details`, or none).
    #[serde(
        skip_serializing_if = "String::is_empty",
        deserialize_with = "or_default"
    )]
    pub mode: String,
    /// The size of the thumbnail view (`mode = "thumbnails"`), in logical pixels; none (0) for
    /// the default. A key of its own, not part of the mode's name, so that 0.4.0, which knows
    /// neither, shows 자세히 and writes both back as they are. Beside another mode it means
    /// nothing to this version, which writes it back as it is ([`UnknownParts::thumb_size`]).
    #[serde(skip_serializing_if = "is_zero", deserialize_with = "or_default")]
    pub thumb_size: u32,
    /// The columns of 자세히 after the name, in their order (`size`, `modified`, `created`,
    /// `accessed`, `kind`, `extension`, `attributes`, `path`); none for the default ones.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "or_default"
    )]
    pub columns: Option<Vec<String>>,
    /// The widths of `columns`, in logical pixels, in the same order; a column without one (or
    /// with 0) is as wide as by default.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "or_default")]
    pub widths: Vec<u32>,
    /// The column whose key sorts first (as `columns` names them, or `name`); none for the
    /// name.
    #[serde(
        skip_serializing_if = "String::is_empty",
        deserialize_with = "or_default"
    )]
    pub sort: String,
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub descending: bool,
    /// The column whose key breaks the ties of the first; none for no second key.
    #[serde(
        skip_serializing_if = "String::is_empty",
        deserialize_with = "or_default"
    )]
    pub then: String,
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub then_descending: bool,
    /// The folders mixed in with the files, rather than first.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub mixed: bool,
    /// 하위 폴더에 적용: the folders below show this view too, unless they have one of their own.
    #[serde(skip_serializing_if = "is_false", deserialize_with = "or_default")]
    pub subfolders: bool,
    /// The keys of a newer version.
    #[serde(flatten)]
    pub extra: toml::Table,
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's `skip_serializing_if` hands the field by reference"
)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's `skip_serializing_if` hands the field by reference"
)]
fn is_true(value: &bool) -> bool {
    *value
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde's `skip_serializing_if` hands the field by reference"
)]
fn is_zero(value: &u32) -> bool {
    *value == 0
}

impl FolderViewSettings {
    /// What the store keeps of this entry. What this version does not know (a mode, a sort
    /// key, a column of a newer version) shows as its default, and is kept as written
    /// ([`UnknownParts`]).
    pub fn stored(&self) -> StoredView {
        let defaults = FolderView::default();
        let mut unknown = UnknownParts::default();
        let columns = match &self.columns {
            None => defaults.columns,
            Some(names) => {
                let mut columns: Vec<ShownColumn> = Vec::new();
                for (i, name) in names.iter().enumerate() {
                    let width = self.widths.get(i).copied().unwrap_or(0);
                    let Some(column) = Column::from_name(name) else {
                        if !unknown.columns.iter().any(|(known, _)| known == name) {
                            unknown.columns.push((name.clone(), width));
                        }
                        continue;
                    };
                    if column == Column::Name || columns.iter().any(|shown| shown.column == column)
                    {
                        continue;
                    }
                    columns.push(ShownColumn::saved(column, width));
                }
                columns
            }
        };
        let key = |name: &str| Column::from_name(name).and_then(Column::sort_key);
        let order = |descending: bool| {
            if descending {
                SortOrder::Descending
            } else {
                SortOrder::Ascending
            }
        };
        let primary = SortBy {
            key: key(&self.sort).unwrap_or(defaults.sort.primary.key),
            order: order(self.descending),
        };
        let secondary = key(&self.then)
            .filter(|then| *then != primary.key)
            .map(|then| SortBy {
                key: then,
                order: order(self.then_descending),
            });
        // The thumbnails at the size the entry gives, kept between the slider's ends; at the
        // default size without one.
        let mode = ViewMode::from_name(&self.mode).map(|mode| match mode {
            ViewMode::Thumbnails { .. } if self.thumb_size > 0 => {
                ViewMode::thumbnails(self.thumb_size)
            }
            mode => mode,
        });
        if mode.is_none() && !self.mode.is_empty() {
            unknown.mode = Some(self.mode.clone());
        }
        // A size beside another mode is no size of this version's: it is kept as written.
        if self.thumb_size > 0 && mode.and_then(ViewMode::thumb_size).is_none() {
            unknown.thumb_size = Some(self.thumb_size);
        }
        if key(&self.sort).is_none() && !self.sort.is_empty() {
            unknown.sort = Some(self.sort.clone());
        }
        if key(&self.then).is_none() && !self.then.is_empty() {
            unknown.then = Some((self.then.clone(), self.then_descending));
        }
        StoredView {
            folder: self.folder.clone(),
            view: FolderView {
                mode: mode.unwrap_or_default(),
                columns,
                sort: SortSpec {
                    primary,
                    secondary,
                    folders_first: !self.mixed,
                    by_folder: false,
                },
            },
            subfolders: self.subfolders,
            unknown,
            extra: self.extra.clone(),
        }
    }

    /// The entry that keeps `stored`, without the defaults, and with what this version did not
    /// know as it was written (the unknown columns after the others).
    pub fn of(stored: &StoredView) -> FolderViewSettings {
        let (view, unknown) = (&stored.view, &stored.unknown);
        let defaults = FolderView::default();
        let mode = match &unknown.mode {
            Some(mode) => mode.clone(),
            None if view.mode == ViewMode::Details => String::new(),
            None => view.mode.name().to_owned(),
        };
        let columns =
            (view.columns != defaults.columns || !unknown.columns.is_empty()).then(|| {
                view.columns
                    .iter()
                    .map(|shown| shown.column.name().to_owned())
                    .chain(unknown.columns.iter().map(|(name, _)| name.clone()))
                    .collect()
            });
        let widths = if columns.is_some() {
            view.columns
                .iter()
                .map(ShownColumn::width_to_save)
                .chain(unknown.columns.iter().map(|&(_, width)| width))
                .collect()
        } else {
            Vec::new()
        };
        let name = |by: SortBy| Column::of_key(by.key).name().to_owned();
        let sort = view.sort;
        let (then, then_descending) = match &unknown.then {
            Some((then, descending)) => (then.clone(), *descending),
            None => (
                sort.secondary.map(name).unwrap_or_default(),
                sort.secondary
                    .is_some_and(|by| by.order == SortOrder::Descending),
            ),
        };
        FolderViewSettings {
            folder: stored.folder.clone(),
            mode,
            // Of the thumbnails this version shows; beside another mode, the one written there.
            thumb_size: match (&unknown.mode, view.mode) {
                (None, ViewMode::Thumbnails { size }) if size != DEFAULT_THUMB_SIZE => size,
                (None, ViewMode::Thumbnails { .. }) => 0,
                _ => unknown.thumb_size.unwrap_or(0),
            },
            columns,
            widths,
            sort: match &unknown.sort {
                Some(sort) => sort.clone(),
                None if sort.primary.key == defaults.sort.primary.key => String::new(),
                None => name(sort.primary),
            },
            descending: sort.primary.order == SortOrder::Descending,
            then,
            then_descending,
            mixed: !sort.folders_first,
            subfolders: stored.subfolders,
            extra: stored.extra.clone(),
        }
    }
}

/// A known key's value as `T`, or `T`'s default when it is no `T` (the wrong type, or a name a
/// newer version added): one odd value does not cost the whole file.
fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.try_into().unwrap_or_default())
}

/// A known flag that is on by default: `false` only when the file says so.
fn or_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(true))
}

/// How long the photos of a slideshow show: one of [`SLIDESHOW_TIMES`], or the default when the
/// value is anything else.
fn slideshow_or_default<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let offered = |seconds: &u16| value.as_integer() == Some(i64::from(*seconds));
    let found = SLIDESHOW_TIMES.into_iter().find(offered);
    Ok(found.unwrap_or(PhotoSettings::default().slideshow))
}

/// How loud a sound plays: 0 to 100, or the default when the value is anything else.
fn volume_or_default<'de, D>(deserializer: D) -> Result<u8, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let volume = value
        .as_integer()
        .and_then(|volume| u8::try_from(volume).ok());
    let volume = volume.filter(|volume| *volume <= 100);
    Ok(volume.unwrap_or(MediaSettings::default().volume))
}

/// Whether the text viewer wraps: it does, unless the file says that it does not.
fn wrap_or_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(TextSettings::default().wrap))
}

/// How large the text of the text viewer is: one of [`TEXT_ZOOMS`], or the default when the value
/// is anything else.
fn text_zoom_or_default<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let zoom = value.as_integer().and_then(|zoom| u16::try_from(zoom).ok());
    let zoom = zoom.filter(|zoom| TEXT_ZOOMS.contains(zoom));
    Ok(zoom.unwrap_or(TextSettings::default().zoom))
}

/// Whether copies join split names: as [`TransferSettings::default`] says, unless the file says.
fn joined_or_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let usual = TransferSettings::default().compose_names;
    Ok(value.as_bool().unwrap_or(usual))
}

/// Whether split names are marked: [`MARKS_SPLIT_NAMES`], unless the file says.
fn mark_or_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.as_bool().unwrap_or(MARKS_SPLIT_NAMES))
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde calls it with a reference"
)]
fn is_usual_mark(mark: &bool) -> bool {
    *mark == MARKS_SPLIT_NAMES
}

/// Whether the names in archives are composed: as the system's own names are, where the file does
/// not say.
fn composed_or_default<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    let usual = rf_archive::Options::default().compose_names;
    Ok(value.as_bool().unwrap_or(usual))
}

/// The version of a file that says none.
fn no_version() -> u32 {
    0
}

/// The file's version: a whole number from 0 up, or 0 for anything else.
fn version_or_zero<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(version_of_value(Some(&value)))
}

fn version_of_value(value: Option<&toml::Value>) -> u32 {
    value
        .and_then(toml::Value::as_integer)
        .and_then(|number| u32::try_from(number).ok())
        .unwrap_or(0)
}

/// Why [`migrate`] could not bring a file to the current version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrateError {
    /// The file is of a newer version than this build writes; it is read as it is, not
    /// migrated.
    #[error("settings of version {found} are newer than version {SETTINGS_VERSION}")]
    Newer { found: u32 },
}

/// Brings the settings file `doc`, of version `from`, up to [`SETTINGS_VERSION`], one version at
/// a time. Pure: it reads and writes no file.
///
/// - 0 → 1: the file gets `version = 1`. Nothing else changes.
/// - 1 → 2: `[layout] hide_tree` (LAY-03 a or c) becomes the tree's mode, `tree`: `true` is
///   `"hidden"`, and `false`, any other value or no key at all the shared tree, `"shared"`
///   (the same screen as before). The flag goes; a `tree` the table has already (a newer
///   version wrote it, and an older one kept it) stays. The file gets `version = 2`.
/// - 2 → 3: the keys of the one window ([`WINDOW_KEYS`]: its place, size and maximized state,
///   its active pane, hidden items and extensions, `[layout]` and `[[panes]]`) leave the top of
///   the file for a table of their own, the first of `[[windows]]` (LAY-07): the file opens as
///   its one window. Their values go as they are, and every other key stays where it is. A file
///   with none of those keys gets no window (the app opens one at the defaults); a list of
///   windows the file has already, which no version 2 wrote, keeps its windows after that one.
///   The file gets `version = 3`.
///
/// A file already at the current version comes back as it is; a newer one is
/// [`MigrateError::Newer`].
pub fn migrate(mut doc: toml::Table, from: u32) -> Result<toml::Table, MigrateError> {
    if from > SETTINGS_VERSION {
        return Err(MigrateError::Newer { found: from });
    }
    let mut at = from;
    while at < SETTINGS_VERSION {
        match at {
            1 => tree_flag_to_mode(&mut doc),
            2 => one_window_to_list(&mut doc),
            _ => {}
        }
        at += 1;
        doc.insert("version".to_owned(), toml::Value::Integer(i64::from(at)));
    }
    Ok(doc)
}

/// The step 1 → 2 of [`migrate`]: `[layout] hide_tree` becomes `tree`.
fn tree_flag_to_mode(doc: &mut toml::Table) {
    let Some(toml::Value::Table(layout)) = doc.get_mut("layout") else {
        return;
    };
    let hidden = layout.remove("hide_tree").and_then(|flag| flag.as_bool()) == Some(true);
    if !layout.contains_key("tree") {
        let mode = if hidden { "hidden" } else { "shared" };
        layout.insert("tree".to_owned(), toml::Value::String(mode.to_owned()));
    }
}

/// The keys of the one window of a file of version 2 or older, which version 3 keeps for each
/// window in `[[windows]]` ([`WindowSession`]).
pub const WINDOW_KEYS: [&str; 8] = [
    "window",
    "window_at",
    "maximized",
    "active_pane",
    "show_hidden",
    "hide_extensions",
    "layout",
    "panes",
];

/// The step 2 → 3 of [`migrate`]: the keys of the one window become the first of `[[windows]]`.
fn one_window_to_list(doc: &mut toml::Table) {
    let window: toml::Table = WINDOW_KEYS
        .iter()
        .filter_map(|key| doc.remove(*key).map(|value| ((*key).to_owned(), value)))
        .collect();
    if window.is_empty() {
        return;
    }
    let mut windows = vec![toml::Value::Table(window)];
    if let Some(toml::Value::Array(more)) = doc.remove("windows") {
        windows.extend(more);
    }
    doc.insert("windows".to_owned(), toml::Value::Array(windows));
}

/// How long a long press is held by default, in milliseconds.
pub const LONG_PRESS_DEFAULT_MS: u16 = 500;
/// The shortest and the longest time a long press can be set to, in milliseconds.
pub const LONG_PRESS_MIN_MS: u16 = 300;
pub const LONG_PRESS_MAX_MS: u16 = 1500;

/// The time of a long press: a whole number brought into [`LONG_PRESS_MIN_MS`] to
/// [`LONG_PRESS_MAX_MS`], or the default when the value is anything else.
fn long_press_ms_or_default<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: Deserializer<'de>,
{
    let value = toml::Value::deserialize(deserializer)?;
    Ok(value.as_integer().map_or(LONG_PRESS_DEFAULT_MS, |ms| {
        u16::try_from(ms.clamp(i64::from(LONG_PRESS_MIN_MS), i64::from(LONG_PRESS_MAX_MS)))
            .unwrap_or(LONG_PRESS_DEFAULT_MS)
    }))
}

/// The folder views as a list, without the entries that are no table; no list at all is none.
fn folder_views_or_default<'de, D>(deserializer: D) -> Result<Vec<FolderViewSettings>, D::Error>
where
    D: Deserializer<'de>,
{
    let toml::Value::Array(views) = toml::Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(views
        .into_iter()
        .filter(toml::Value::is_table)
        .filter_map(|view| view.try_into().ok())
        .collect())
}

/// The favorites as a list, without the entries that are no table or name no folder; no list at
/// all is none.
fn favorites_or_default<'de, D>(deserializer: D) -> Result<Vec<Favorite>, D::Error>
where
    D: Deserializer<'de>,
{
    let toml::Value::Array(favorites) = toml::Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(favorites
        .into_iter()
        .filter(toml::Value::is_table)
        .filter_map(|favorite| favorite.try_into::<Favorite>().ok())
        .filter(|favorite| !favorite.path.is_empty())
        .collect())
}

/// The windows as a list, without the entries that are no table; no list at all is none.
fn windows_or_default<'de, D>(deserializer: D) -> Result<Vec<WindowSession>, D::Error>
where
    D: Deserializer<'de>,
{
    let toml::Value::Array(windows) = toml::Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(windows
        .into_iter()
        .filter(toml::Value::is_table)
        .map(|window| window.try_into().unwrap_or_default())
        .collect())
}

/// The panes as a list, each one that cannot be read an empty pane; no list at all is none.
fn panes_or_default<'de, D>(deserializer: D) -> Result<Vec<PaneSettings>, D::Error>
where
    D: Deserializer<'de>,
{
    let toml::Value::Array(panes) = toml::Value::deserialize(deserializer)? else {
        return Ok(Vec::new());
    };
    Ok(panes
        .into_iter()
        .map(|pane| pane.try_into().unwrap_or_default())
        .collect())
}

/// What the window showed when the app last ended, as folders: the tabs of each pane and the
/// one that shows, the pane with the keyboard, whether hidden items show, and the layout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// The left pane, then the right one.
    pub panes: [SessionPane; 2],
    /// 0 left, 1 right.
    pub active_pane: usize,
    pub show_hidden: bool,
    /// The names of files show no extensions.
    pub hide_extensions: bool,
    pub layout: Layout,
}

/// The tabs of one pane: their folders in order, the position of the one that shows, and which
/// are pinned. A pane without tabs opens its default folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionPane {
    pub tabs: Vec<VPath>,
    pub active: usize,
    /// Whether each tab is pinned, in the order of `tabs`, as far as the last pinned one
    /// ([`pinned_flags`]): a tab without a flag is not.
    pub pinned: Vec<bool>,
}

/// What a look at a folder of the last run's tabs found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// It is there (or a link to it is).
    Folder,
    /// It is gone: the folders that held it are there, and it is not.
    Gone,
    /// Its drive, share or volume is not there (unplugged, not connected yet): it may come
    /// back.
    Offline,
}

/// A tab of a restored [`Session`] that shows home in place of its folder `path`: one not
/// looked at in time (a slow or sleeping drive), which goes to its folder once that is found,
/// or one on a drive that is not there. Until the user moves the tab, the settings keep `path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    /// The pane: 0 left, 1 right.
    pub side: usize,
    /// The tab's position in the pane.
    pub tab: usize,
    /// The folder the tab showed.
    pub path: VPath,
}

impl Session {
    /// Every folder of the tabs, each once, in the order of the panes and their tabs.
    pub fn folders(&self) -> Vec<VPath> {
        let mut folders: Vec<VPath> = Vec::new();
        for path in self.panes.iter().flat_map(|pane| &pane.tabs) {
            if !folders.contains(path) {
                folders.push(path.clone());
            }
        }
        folders
    }

    /// The session to open at the start, with what `look` found at each tab's folder: a folder
    /// that is gone shows `home` instead. A folder on a drive that is not there, or one `look`
    /// cannot tell about yet (`None`: a slow or sleeping drive), shows `home` too, so the window
    /// need not wait for it, and its tab comes back as a [`Waiting`].
    pub fn resolve(
        mut self,
        home: &VPath,
        mut look: impl FnMut(&VPath) -> Option<Found>,
    ) -> (Session, Vec<Waiting>) {
        let mut waiting = Vec::new();
        for (side, pane) in self.panes.iter_mut().enumerate() {
            for (tab, path) in pane.tabs.iter_mut().enumerate() {
                match look(path) {
                    Some(Found::Folder) => continue,
                    Some(Found::Gone) => {}
                    Some(Found::Offline) | None => waiting.push(Waiting {
                        side,
                        tab,
                        path: path.clone(),
                    }),
                }
                home.clone_into(path);
            }
        }
        (self, waiting)
    }

    /// The session with `folder`, the folder the app was asked to open, showing in the left
    /// pane, which gets the keyboard: in the left tab that shows it already, in the one that
    /// stands in for it (it shows the folder now, as asked, and no longer waits in `waiting`),
    /// or else in a new tab after the others. The other tabs of `waiting` show home in place of
    /// their folder, so they are not taken for it. `found` is what a look at `folder` found, if
    /// it was looked at in time: a folder that is gone adds no tab to a pane that has some
    /// (asked for at every start, it would add one each time), and leaves the session as it is.
    /// `true` when the session shows the folder.
    #[must_use]
    pub fn with_start(
        mut self,
        folder: VPath,
        found: Option<Found>,
        waiting: &mut Vec<Waiting>,
    ) -> (Session, bool) {
        let left = &mut self.panes[0];
        let standing_in = |tab: usize| waiting.iter().any(|w| w.side == 0 && w.tab == tab);
        let shown = left
            .tabs
            .iter()
            .enumerate()
            .position(|(tab, path)| *path == folder && !standing_in(tab));
        let stand_in = || {
            waiting
                .iter()
                .position(|w| w.side == 0 && w.path == folder && w.tab < left.tabs.len())
        };
        left.active = match (shown, stand_in()) {
            (Some(tab), _) => tab,
            (None, Some(index)) => {
                let tab = waiting.remove(index).tab;
                left.tabs[tab] = folder;
                tab
            }
            (None, None) if found == Some(Found::Gone) && !left.tabs.is_empty() => {
                return (self, false);
            }
            (None, None) => {
                left.tabs.push(folder);
                left.tabs.len() - 1
            }
        };
        self.active_pane = 0;
        (self, true)
    }
}

impl WindowSession {
    /// The tabs and which are pinned, the active pane, the hidden items and the layout. A tab
    /// whose folder does not read back as a path is left out (it stays in the file, with its
    /// pin, [`WindowSession::set_session`]); the tab that shows stays the same one when it is kept,
    /// and is the first otherwise.
    pub fn session(&self) -> Session {
        let pane = |side: usize| {
            let mut pane = SessionPane::default();
            let Some(stored) = self.panes.get(side) else {
                return pane;
            };
            // The folders of the pins not given to a tab yet.
            let mut pins: Vec<VPath> = stored
                .pinned
                .iter()
                .filter_map(|uri| VPath::parse(uri).ok())
                .collect();
            let mut pinned = Vec::new();
            for (i, uri) in stored.tabs.iter().enumerate() {
                if let Ok(path) = VPath::parse(uri) {
                    if i == stored.active {
                        pane.active = pane.tabs.len();
                    }
                    let pin = pins.iter().position(|pin| *pin == path);
                    pinned.push(pin.map(|at| pins.remove(at)).is_some());
                    pane.tabs.push(path);
                }
            }
            pane.pinned = pinned_flags(pinned);
            pane
        };
        Session {
            panes: [pane(0), pane(1)],
            active_pane: self.active_pane.min(1),
            show_hidden: self.show_hidden,
            hide_extensions: self.hide_extensions,
            layout: self.layout.layout(),
        }
    }

    /// Takes `session` in, keeping the keys and the panes of a newer version, and the tabs whose
    /// folder this version cannot read, with their pins, after the others.
    pub fn set_session(&mut self, session: &Session) {
        if self.panes.len() < 2 {
            self.panes.resize_with(2, PaneSettings::default);
        }
        for (stored, pane) in self.panes.iter_mut().zip(&session.panes) {
            let unread: Vec<String> = stored
                .tabs
                .iter()
                .filter(|uri| VPath::parse(uri).is_err())
                .cloned()
                .collect();
            // A pin of a tab this version cannot read does not read back as a path either.
            let unread_pins = stored
                .pinned
                .iter()
                .filter(|uri| VPath::parse(uri).is_err())
                .cloned();
            let pins = pane
                .tabs
                .iter()
                .zip(&pane.pinned)
                .filter(|&(_, &pinned)| pinned)
                .map(|(path, _)| path.to_uri());
            stored.pinned = pins.chain(unread_pins).collect();
            stored.tabs = pane.tabs.iter().map(VPath::to_uri).chain(unread).collect();
            stored.active = pane.active;
        }
        self.active_pane = session.active_pane;
        self.show_hidden = session.show_hidden;
        self.hide_extensions = session.hide_extensions;
        self.layout.set(session.layout);
    }

    /// Where the window was when the app last ended ([`crate::state::placement`] puts it on
    /// the screens there are now): its size as [`WindowSession::window_size`] gives it, its place
    /// and whether it was maximized.
    pub fn saved_place(&self) -> SavedPlace {
        SavedPlace {
            position: self.window_at,
            size: self.window_size(),
            maximized: self.maximized,
        }
    }

    /// The size the window opens at, in logical pixels: the stored one, kept between
    /// [`MIN_WINDOW`] and [`MAX_WINDOW`]; `None` without one.
    pub fn window_size(&self) -> Option<(u32, u32)> {
        self.window.map(|(width, height)| {
            (
                width.clamp(MIN_WINDOW.0, MAX_WINDOW.0),
                height.clamp(MIN_WINDOW.1, MAX_WINDOW.1),
            )
        })
    }
}

/// What [`load`] found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub settings: Settings,
    /// Whether the settings may be written back. `false` when a settings file is there that
    /// could not be read (an I/O error) or could not be moved to its backup: a save would
    /// replace it unread, so the run keeps what it changes to itself.
    pub writable: bool,
    /// Where the settings file that could not be used was moved to ([`ConfigFile::backup_name`]): the
    /// window tells of it once it is open ([`crate::words::settings_backed_up`]).
    pub backup: Option<PathBuf>,
}

impl Settings {
    /// The theme, how its light moves, whose accent color it has, the density and the size of text.
    pub fn look(&self) -> Look {
        Look {
            theme: self.theme,
            motion: self.light_motion,
            follow_accent: self.follow_accent,
            density: self.density,
            font_scale: self.font_scale,
        }
    }

    /// Takes in what `look` says.
    pub fn set_look(&mut self, look: Look) {
        self.theme = look.theme;
        self.light_motion = look.motion;
        self.follow_accent = look.follow_accent;
        self.density = look.density;
        self.font_scale = look.font_scale;
    }

    /// The windows to open (LAY-07), in the order they opened, and the place in that list of
    /// the one that was active last: those of the file, or one at the defaults when it has none
    /// (a first run, a file of version 2 or older that had no window's keys). A place past the
    /// list is the last window.
    pub fn window_list(&self) -> (Vec<WindowSession>, usize) {
        let windows = if self.windows.is_empty() {
            vec![WindowSession::default()]
        } else {
            self.windows.clone()
        };
        let active = self.active_window.min(windows.len() - 1);
        (windows, active)
    }

    /// The recent targets that read back as paths, in their order.
    pub fn recent(&self) -> Vec<VPath> {
        self.recent_targets
            .iter()
            .filter_map(|uri| VPath::parse(uri).ok())
            .collect()
    }

    pub fn set_recent(&mut self, targets: &[VPath]) {
        self.recent_targets = targets.iter().map(VPath::to_uri).collect();
    }

    /// The folders visited last that read back as paths, the latest first.
    pub fn recent_visits(&self) -> Vec<VPath> {
        self.recent_folders
            .iter()
            .filter_map(|uri| VPath::parse(uri).ok())
            .collect()
    }

    pub fn set_recent_visits(&mut self, folders: &[VPath]) {
        self.recent_folders = folders.iter().map(VPath::to_uri).collect();
    }

    /// The views remembered per folder, with this system's rule of case. A file with more than
    /// the store keeps keeps the ones used last.
    pub fn views(&self) -> ViewStore {
        ViewStore::new(
            self.folder_views
                .iter()
                .map(FolderViewSettings::stored)
                .collect(),
            Os::CURRENT,
        )
    }

    /// Takes the views of `store` in, the one used longest ago first, with the keys of a newer
    /// version each kept.
    pub fn set_views(&mut self, store: &ViewStore) {
        self.folder_views = store.entries().map(FolderViewSettings::of).collect();
    }

    /// Where the job panel's own window was when it last had a place of its own (LAY-09;
    /// [`crate::state::job_placement`] puts it on the screens there are now): its corner, and
    /// its size kept between [`MIN_JOB_WINDOW`] and [`MAX_WINDOW`]. Never maximized: that window
    /// opens at a size of its own.
    pub fn job_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.job_window, MIN_JOB_WINDOW)
    }

    /// Where the photo viewer's window was (VIEW-04), as [`Settings::job_window_place`] tells it of
    /// the job panel's.
    pub fn photo_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.photo_window, MIN_VIEWER_WINDOW)
    }

    /// Where the text viewer's window was (VIEW-06), likewise.
    pub fn text_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.text_window, MIN_VIEWER_WINDOW)
    }

    /// Where the PDF viewer's window was (VIEW-05), likewise.
    pub fn pdf_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.pdf_window, MIN_VIEWER_WINDOW)
    }

    /// Where the window that compares two folders was (SYNC-01), likewise.
    pub fn compare_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.compare_window, MIN_COMPARE_WINDOW)
    }

    /// Where the window that finds duplicate files was (DUP-02), likewise.
    pub fn dups_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.dups_window, MIN_DUPS_WINDOW)
    }

    /// Where the window that shows what takes the room of a disk was, likewise.
    pub fn usage_window_place(&self) -> SavedPlace {
        WindowPlace::of(self.usage_window, MIN_USAGE_WINDOW)
    }

    /// The text of `settings.toml` for these settings. Two settings are the same to save when
    /// their texts are: a newer version's `nan` is never equal to itself as a value.
    ///
    /// The window asks for it after every change, to see whether there is anything to save, and
    /// most changes leave the folder views (up to a thousand of them) as they were: their text
    /// is made once for each set of them, and put after the rest.
    pub fn to_text(&self) -> io::Result<String> {
        let head = Settings {
            version: self.version.max(SETTINGS_VERSION),
            theme: self.theme,
            light_motion: self.light_motion,
            follow_accent: self.follow_accent,
            density: self.density,
            font_scale: self.font_scale,
            language: self.language,
            format: self.format,
            sizes: self.sizes.clone(),
            ai: self.ai.clone(),
            active_window: self.active_window,
            job_window: self.job_window,
            photo_window: self.photo_window,
            text_window: self.text_window,
            pdf_window: self.pdf_window,
            compare_window: self.compare_window,
            dups_window: self.dups_window,
            usage_window: self.usage_window,
            recent_targets: self.recent_targets.clone(),
            drag_default: self.drag_default,
            move_undo_toast: self.move_undo_toast,
            system_menu_first: self.system_menu_first,
            show_thumbnails: self.show_thumbnails,
            system_icons: self.system_icons,
            long_press: self.long_press,
            long_press_ms: self.long_press_ms,
            checkbox_select: self.checkbox_select,
            mark_split_names: self.mark_split_names,
            filter_by: self.filter_by,
            flat_view: self.flat_view,
            on_error: self.on_error,
            pick_start: self.pick_start,
            open_in: self.open_in,
            archives: self.archives,
            transfers: self.transfers,
            rename: self.rename.clone(),
            photos: self.photos,
            text: self.text,
            pdf: self.pdf,
            media: self.media,
            win_e_opens: self.win_e_opens,
            replace_explorer: self.replace_explorer,
            win_e: self.win_e,
            escape_key: self.escape_key,
            resident: self.resident,
            file_viewer: self.file_viewer,
            check_updates: self.check_updates,
            favorites: self.favorites.clone(),
            favorites_emptied: self.favorites_emptied,
            recent_folders: self.recent_folders.clone(),
            recent_folded: self.recent_folded,
            labels_folded: self.labels_folded,
            windows: self.windows.clone(),
            folder_views: Vec::new(),
            extra: self.extra.clone(),
        };
        let mut text = toml::to_string(&head).map_err(io::Error::other)?;
        if self.folder_views.is_empty() {
            return Ok(text);
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&folder_views_text(&self.folder_views)?);
        Ok(text)
    }

    /// Writes the settings to `config_dir` at once ([`ConfigFile::write`]). Blocks on the disk.
    pub fn save(&self, config_dir: &Path) -> io::Result<()> {
        FILE.write(config_dir, &self.to_text()?)
    }

    /// Whether [`Settings::save`] can write to `config_dir`, for a change that must not be made
    /// without it: the settings there are written as they are, and where there are none yet,
    /// only a file that goes at once. Blocks on the disk.
    pub fn try_save(&self, config_dir: &Path) -> io::Result<()> {
        if FILE.path(config_dir).exists() {
            return self.save(config_dir);
        }
        FILE.try_write(config_dir, &self.to_text()?)
    }
}

/// The text of `views` as `[[folder_views]]` tables ([`Settings::to_text`]): made once for each
/// set of views on this thread, and kept until another set comes.
fn folder_views_text(views: &[FolderViewSettings]) -> io::Result<String> {
    thread_local! {
        static LAST: RefCell<Option<(Vec<FolderViewSettings>, String)>> = const { RefCell::new(None) };
    }
    #[derive(Serialize)]
    struct Views<'a> {
        folder_views: &'a [FolderViewSettings],
    }
    LAST.with_borrow_mut(|last| {
        if let Some((known, text)) = last.as_ref()
            && known.as_slice() == views
        {
            return Ok(text.clone());
        }
        let text = toml::to_string(&Views {
            folder_views: views,
        })
        .map_err(io::Error::other)?;
        *last = Some((views.to_vec(), text.clone()));
        Ok(text)
    })
}

/// Reads `settings.toml` in `config_dir`. Without one (the first run) the settings are the
/// defaults. A file of an older version is migrated ([`migrate`]) in memory; the file itself
/// is upgraded by the next save. A file of a newer version is read as well as it can be and
/// kept as it is (the keys it does not know in `extra`). One that cannot be used (it does not
/// parse, is not text, is too large, or a newer version's that even the tolerant read cannot
/// use) is moved to `settings.toml.bak-<YYYYMMDD-HHMMSS>` ([`ConfigFile::backup_name`], local time, a
/// name taken gets `-2`, `-3`, …) and the settings are the defaults, with [`Loaded::backup`]
/// telling where it went. One that cannot be read (an I/O error), or that cannot be moved,
/// stays where it is, and the settings are the defaults but not [`Loaded::writable`]: a save
/// would replace it unread.
///
/// It reads a small local file and is called once at the start, before the window shows: the
/// UI thread may call it then.
pub fn load(config_dir: &Path) -> Loaded {
    load_with(config_dir, &local_now, &rename_retrying)
}

/// [`load`] with the clock and the move of a file that cannot be used given: the tests set the
/// time and make the move fail.
fn load_with(
    config_dir: &Path,
    now: &dyn Fn() -> jiff::civil::DateTime,
    rename: Rename<'_>,
) -> Loaded {
    let unusable = match FILE.read(config_dir) {
        Ok(text) => match parse(&text) {
            Some(settings) => {
                return Loaded {
                    settings,
                    writable: true,
                    backup: None,
                };
            }
            None => true,
        },
        Err(error) => match error.kind() {
            io::ErrorKind::NotFound => {
                return Loaded {
                    settings: Settings::default(),
                    writable: true,
                    backup: None,
                };
            }
            // Not text, or far too large: no settings file this app wrote.
            io::ErrorKind::InvalidData => true,
            _ => false,
        },
    };
    let backup = unusable
        .then(|| FILE.set_aside(config_dir, now(), rename))
        .flatten();
    Loaded {
        settings: Settings::default(),
        // Only a file that is out of the way may be written over.
        writable: backup.is_some(),
        backup,
    }
}

/// The settings `text` says: its version found, migrated if older, and read leniently. `None`
/// for text that does not parse, or that no version of the reader can use.
fn parse(text: &str) -> Option<Settings> {
    let doc: toml::Table = toml::from_str(text).ok()?;
    let from = version_of_value(doc.get("version"));
    let doc = if from < SETTINGS_VERSION {
        migrate(doc, from).ok()?
    } else {
        doc
    };
    doc.try_into().ok()
}

/// How the windows look by the settings: the theme, how its light moves, whose accent color it has,
/// the density and the size of the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub theme: ThemeChoice,
    pub motion: Motion,
    /// Whether the plain themes take the system's accent color.
    pub follow_accent: bool,
    pub density: Density,
    pub font_scale: FontScale,
}

/// The look of `settings.toml` in `config_dir`, for a window shown while another instance runs
/// (it says so): the file is only read. Without a file, or with one [`load`] would not take, it
/// is the default look. A small local file; the UI thread may call it.
pub fn peek_look(config_dir: &Path) -> Look {
    peek(config_dir)
        .map(|settings| settings.look())
        .unwrap_or_default()
}

/// The language `settings.toml` in `config_dir` names, for the start of the app, before it
/// knows whether another instance runs and before `--cleanup` (`i18n::start_language`): the
/// file is only read, never moved, and [`load`] sets a file that cannot be used aside later, as
/// it always has. Without a file, or with one [`load`] would not take, it is the system's. A
/// small local file, read once before any window shows.
pub fn peek_language(config_dir: &Path) -> LanguageChoice {
    peek(config_dir)
        .map(|settings| settings.language)
        .unwrap_or_default()
}

/// The settings of `settings.toml` in `config_dir`, read and left as it is: `None` without a
/// file or for one [`load`] would not take.
fn peek(config_dir: &Path) -> Option<Settings> {
    FILE.read(config_dir).ok().and_then(|text| parse(&text))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::config_file::Saver;
    use crate::state::MAX_COLUMN_WIDTH;
    use crate::state::{
        Column, FolderView, Layout, MAX_THUMB_SIZE, MIN_THUMB_SIZE, TreeMode, ViewMode, ViewStore,
    };

    fn folder(dir: &Path, name: &str) -> VPath {
        VPath::local(dir.join(name)).expect("a local path")
    }

    /// Settings at their defaults but for the one window they keep, `part`.
    fn one_window(part: WindowSession) -> Settings {
        Settings {
            windows: vec![part],
            ..Settings::default()
        }
    }

    /// The part of `settings` of the window that was active last (one at the defaults when
    /// they keep none).
    fn first(settings: &Settings) -> WindowSession {
        let (mut windows, active) = settings.window_list();
        windows.swap_remove(active)
    }

    /// The part of `settings` of the window that was active last, made at the defaults when
    /// they keep none.
    fn first_mut(settings: &mut Settings) -> &mut WindowSession {
        if settings.windows.is_empty() {
            settings.windows.push(WindowSession::default());
        }
        let active = settings.active_window.min(settings.windows.len() - 1);
        &mut settings.windows[active]
    }

    /// Settings with something in every field, keys of a newer version among them.
    fn full(dir: &Path) -> Settings {
        let mut settings = Settings {
            theme: ThemeChoice::Dark,
            windows: vec![WindowSession {
                show_hidden: true,
                window: Some((1500, 900)),
                window_at: Some((-1200, 40)),
                maximized: true,
                ..WindowSession::default()
            }],
            drag_default: DragDefault::Ask,
            move_undo_toast: false,
            system_menu_first: true,
            long_press: false,
            long_press_ms: 800,
            checkbox_select: true,
            filter_by: FilterBy::Regex,
            flat_view: Flat::ByFolder,
            on_error: OnError::Ask,
            pick_start: PickStart::Last,
            open_in: OpenIn::Window,
            archives: ArchiveSettings {
                open_here: false,
                ..ArchiveSettings::default()
            },
            transfers: TransferSettings {
                verify: Verified::Always,
                ..TransferSettings::default()
            },
            photos: PhotoSettings {
                on_open: true,
                slideshow: 10,
            },
            win_e_opens: WinEOpens::ThisPc,
            ai: ai::tests::full(dir),
            ..Settings::default()
        };
        first_mut(&mut settings).set_session(&Session {
            panes: [
                SessionPane {
                    tabs: vec![folder(dir, "a"), folder(dir, "설계 문서")],
                    active: 1,
                    pinned: vec![true],
                },
                SessionPane {
                    tabs: vec![folder(dir, "c")],
                    active: 0,
                    pinned: Vec::new(),
                },
            ],
            active_pane: 1,
            show_hidden: true,
            hide_extensions: true,
            layout: odd_layout(),
        });
        settings.set_recent(&[folder(dir, "r1"), folder(dir, "r2")]);
        settings.favorites = vec![
            Favorite::new("작업", &folder(dir, "work")),
            Favorite::new("사진 \"원본\"", &folder(dir, "설계 문서")),
        ];
        settings.set_recent_visits(&[folder(dir, "v1"), folder(dir, "v2")]);
        settings.recent_folded = true;
        settings.labels_folded = true;
        settings.favorites_emptied = true;
        settings
            .extra
            .insert("future_value".to_owned(), toml::Value::Integer(7));
        let mut table = toml::Table::new();
        table.insert(
            "density".to_owned(),
            toml::Value::String("compact".to_owned()),
        );
        settings
            .extra
            .insert("future_table".to_owned(), toml::Value::Table(table));
        first_mut(&mut settings).panes[1]
            .extra
            .insert("split".to_owned(), toml::Value::Float(0.5));
        settings.set_views(&odd_views(dir));
        settings
    }

    /// Views of three folders, with every value of a view off its default in one of them.
    fn odd_views(dir: &Path) -> ViewStore {
        let mut store = ViewStore::default();
        let mut icons = FolderView {
            mode: ViewMode::LargeIcons,
            ..FolderView::default()
        };
        store.remember(&folder(dir, "a"), icons.clone());
        icons.mode = ViewMode::List;
        store.apply_to_subfolders(&folder(dir, "사진"), icons);
        let mut odd = FolderView::default();
        odd.toggle_column(Column::Kind);
        odd.toggle_column(Column::Attributes);
        odd.toggle_column(Column::Created);
        odd.move_column(2, 0);
        odd.set_width(Column::Size, 88);
        odd.sort_by(rf_vfs::SortKey::Modified, false);
        odd.sort_by(rf_vfs::SortKey::Modified, false);
        odd.sort_by(rf_vfs::SortKey::Extension, true);
        odd.sort.folders_first = false;
        store.remember(&folder(dir, "c"), odd);
        // What is in the files: every such column, and an order by two of them.
        let mut told = FolderView::default();
        for column in Column::OPTIONAL.into_iter().filter(|it| it.needs_facts()) {
            told.toggle_column(column);
        }
        told.set_width(Column::Album, 222);
        told.sort_by(rf_vfs::SortKey::Artist, false);
        told.sort_by(rf_vfs::SortKey::Album, true);
        store.remember(&folder(dir, "노래"), told);
        store
    }

    /// A layout with every value off its default.
    fn odd_layout() -> Layout {
        let mut layout = Layout::default();
        layout.dual = false;
        layout.stacked = true;
        layout.tree = TreeMode::PerPane;
        layout.preview = true;
        layout.jobs_window = true;
        layout.toolbar = false;
        layout.set_share(0.3);
        layout
    }

    fn writable(settings: Settings) -> Loaded {
        Loaded {
            settings,
            writable: true,
            backup: None,
        }
    }

    /// The names in `dir` that start like a backup, sorted.
    fn backups(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("the folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .into_string()
                    .expect("text")
            })
            .filter(|name| name.starts_with("settings.toml.bak-"))
            .collect();
        names.sort();
        names
    }

    /// 2026-11-06 14:32:07, the time every test of the backups runs at.
    fn at() -> jiff::civil::DateTime {
        jiff::civil::date(2026, 11, 6).at(14, 32, 7, 0)
    }

    const STAMPED: &str = "settings.toml.bak-20261106-143207";

    fn load_at(dir: &Path) -> Loaded {
        load_with(dir, &at, &rename_retrying)
    }

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = full(dir.path());

        settings.save(dir.path()).expect("saved");
        assert!(dir.path().join(FILE_NAME).is_file());
        assert!(!FILE.temp_path(dir.path()).exists());
        let loaded = load(dir.path());

        assert_eq!(loaded, writable(settings.clone()));
        assert_eq!(
            first(&loaded.settings).session(),
            first(&settings).session()
        );
        assert_eq!(first(&loaded.settings).session().layout, odd_layout());
        assert!(first(&loaded.settings).session().hide_extensions);
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).expect("read");
        assert!(text.contains("hide_extensions = true"), "{text}");
        assert_eq!(
            loaded.settings.recent(),
            [folder(dir.path(), "r1"), folder(dir.path(), "r2")]
        );
        // A second save replaces the first.
        let mut changed = loaded.settings;
        changed.theme = ThemeChoice::Light;
        changed.save(dir.path()).expect("saved again");
        assert_eq!(load(dir.path()).settings.theme, ThemeChoice::Light);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_name_that_is_not_text_round_trips() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().expect("a temp dir");
        let odd = VPath::local(dir.path().join(OsStr::from_bytes(b"caf\xE9 \xFF")))
            .expect("a local path");
        let mut settings = Settings::default();
        first_mut(&mut settings).set_session(&Session {
            panes: [
                SessionPane {
                    tabs: vec![odd.clone()],
                    active: 0,
                    pinned: Vec::new(),
                },
                SessionPane::default(),
            ],
            ..Session::default()
        });
        settings.save(dir.path()).expect("saved");

        assert_eq!(
            first(&load(dir.path()).settings).session().panes[0].tabs,
            [odd]
        );
    }

    #[test]
    fn missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().expect("a temp dir");
        assert_eq!(load(dir.path()), writable(Settings::default()));
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        assert_eq!(Settings::default().theme, ThemeChoice::Glow);
        assert_eq!(first(&Settings::default()).window_size(), None);
    }

    #[test]
    fn the_theme_is_peeked_at_without_touching_the_file() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        assert_eq!(peek_look(dir.path()).theme, ThemeChoice::Glow);
        assert!(!file.exists());
        std::fs::write(&file, "theme = \"dark\"\nshow_hidden = true\n").expect("written");
        assert_eq!(peek_look(dir.path()).theme, ThemeChoice::Dark);
        // A broken file stays where it is, for the instance that runs to look at.
        let broken = "theme = \"dark\"\npanes = [[[[\n";
        std::fs::write(&file, broken).expect("written");
        assert_eq!(peek_look(dir.path()).theme, ThemeChoice::Glow);
        assert_eq!(std::fs::read_to_string(&file).expect("read"), broken);
        assert_eq!(backups(dir.path()), Vec::<String>::new());
    }

    #[test]
    fn the_extensions_are_written_only_when_hidden() {
        let shown = Settings::default().to_text().expect("text");
        assert!(!shown.contains("hide_extensions"), "{shown}");
        let hidden = one_window(WindowSession {
            hide_extensions: true,
            ..WindowSession::default()
        });
        let text = hidden.to_text().expect("text");
        assert!(text.contains("hide_extensions = true"), "{text}");
        // A value this version cannot read shows them.
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(dir.path().join(FILE_NAME), "hide_extensions = \"yes\"\n").expect("written");
        assert!(!first(&load(dir.path()).settings).hide_extensions);
    }

    #[test]
    fn the_drag_settings_round_trip_and_take_their_defaults_when_missing() {
        // A drop moves, a dragged move offers its undo, a right click shows the app's menu.
        let defaults = Settings::default();
        assert_eq!(defaults.drag_default, DragDefault::Move);
        assert!(defaults.move_undo_toast);
        assert!(!defaults.system_menu_first);

        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let drag = |settings: &Settings| {
            (
                settings.drag_default,
                settings.move_undo_toast,
                settings.system_menu_first,
            )
        };
        for (default, name) in [
            (DragDefault::Move, "move"),
            (DragDefault::Copy, "copy"),
            (DragDefault::System, "system"),
            (DragDefault::Ask, "ask"),
        ] {
            let settings = Settings {
                drag_default: default,
                move_undo_toast: false,
                system_menu_first: true,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(
                text.contains(&format!("drag_default = \"{name}\"")),
                "{text}"
            );
            assert_eq!(load(dir.path()), writable(settings));
        }
        // A file of the demos before, without the keys, takes the defaults.
        std::fs::write(&file, "theme = \"dark\"\n").expect("written");
        assert_eq!(
            drag(&load(dir.path()).settings),
            (DragDefault::Move, true, false)
        );
        // So do values this version cannot read: one odd value does not cost the others.
        std::fs::write(
            &file,
            "drag_default = \"fling\"\nmove_undo_toast = \"yes\"\nsystem_menu_first = 1\n\
             theme = \"dark\"\n",
        )
        .expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(drag(&loaded), (DragDefault::Move, true, false));
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_way_of_the_filter_is_kept_and_an_unknown_one_is_the_default() {
        assert_eq!(Settings::default().filter_by, FilterBy::Wildcards);
        assert_eq!(FilterBy::Wildcards.syntax(), PatternSyntax::Loose);
        assert_eq!(FilterBy::Text.syntax(), PatternSyntax::Text);
        assert_eq!(FilterBy::Regex.syntax(), PatternSyntax::Regex);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (choice, line) in [
            (FilterBy::Wildcards, None),
            (FilterBy::Text, Some("filter_by = \"text\"")),
            (FilterBy::Regex, Some("filter_by = \"regex\"")),
        ] {
            let settings = Settings {
                filter_by: choice,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            match line {
                Some(line) => assert!(text.contains(line), "{text}"),
                // The default is not written: a 0.8.0 file saves as it did.
                None => assert!(!text.contains("filter_by"), "{text}"),
            }
            assert_eq!(load(dir.path()), writable(settings));
        }
        std::fs::write(&file, "filter_by = \"smell\"\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(loaded.filter_by, FilterBy::Wildcards);
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_rows_of_the_flat_view_are_kept_and_unknown_ones_are_the_files() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (choice, line) in [
            (Flat::Files, None),
            (Flat::All, Some("flat_view = \"all\"")),
            (Flat::ByFolder, Some("flat_view = \"by-folder\"")),
        ] {
            let settings = Settings {
                flat_view: choice,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            match line {
                Some(line) => assert!(text.contains(line), "{text}"),
                None => assert!(!text.contains("flat_view"), "{text}"),
            }
            assert_eq!(load(dir.path()), writable(settings));
        }
        std::fs::write(&file, "flat_view = 3\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(loaded.flat_view, Flat::Files);
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_error_choice_round_trips_and_an_older_file_carries_on() {
        // The default is what the demos before did: carry on, and list the failures at the end.
        let defaults = Settings::default();
        assert_eq!(defaults.on_error, OnError::Continue);
        assert_eq!(OnError::Continue.policy(), rf_jobs::ErrorPolicy::Continue);
        assert_eq!(OnError::Ask.policy(), rf_jobs::ErrorPolicy::Ask);

        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (choice, name) in [(OnError::Continue, "continue"), (OnError::Ask, "ask")] {
            let settings = Settings {
                on_error: choice,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(text.contains(&format!("on_error = \"{name}\"")), "{text}");
            // The key adds no version: the file is still the version it was.
            assert!(
                text.contains(&format!("version = {SETTINGS_VERSION}")),
                "{text}"
            );
            assert_eq!(load(dir.path()), writable(settings));
        }
        assert_eq!(SETTINGS_VERSION, 3);
        // A 0.4.0 file, which has its version and no such key, loads as it is (brought to
        // version 3) and carries on.
        std::fs::write(
            &file,
            "version = 1\ntheme = \"dark\"\ndrag_default = \"copy\"\nmove_undo_toast = false\n\
             \n[layout]\nhide_tree = true\n",
        )
        .expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert_eq!(loaded.settings.on_error, OnError::Continue);
        assert_eq!(loaded.settings.version, 3);
        assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        assert_eq!(loaded.settings.drag_default, DragDefault::Copy);
        assert!(!loaded.settings.move_undo_toast);
        assert_eq!(first(&loaded.settings).layout.tree, TreeSetting::Hidden);
        // A value this version cannot read carries on too, and costs no other key.
        std::fs::write(&file, "on_error = \"panic\"\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(loaded.on_error, OnError::Continue);
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn where_the_picker_starts_round_trips_and_an_older_file_starts_at_the_other_pane() {
        // The other pane's folder, as the demos before had it (PICK-05's default).
        assert_eq!(Settings::default().pick_start, PickStart::Opposite);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (choice, name) in [(PickStart::Opposite, "opposite"), (PickStart::Last, "last")] {
            let settings = Settings {
                pick_start: choice,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(text.contains(&format!("pick_start = \"{name}\"")), "{text}");
            // The key adds no version.
            assert!(
                text.contains(&format!("version = {SETTINGS_VERSION}")),
                "{text}"
            );
            assert_eq!(load(dir.path()), writable(settings));
        }
        // A 0.4.0 file has no such key: it starts at the other pane, and loads as it is.
        std::fs::write(
            &file,
            "version = 1\ntheme = \"dark\"\non_error = \"ask\"\n\n[layout]\nhide_tree = true\n",
        )
        .expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert_eq!(loaded.settings.pick_start, PickStart::Opposite);
        assert_eq!(loaded.settings.on_error, OnError::Ask);
        assert_eq!(first(&loaded.settings).layout.tree, TreeSetting::Hidden);
        // A value this version cannot read starts there too, and costs no other key.
        std::fs::write(&file, "pick_start = 3\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(loaded.pick_start, PickStart::Opposite);
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn where_an_outside_folder_opens_round_trips_and_an_older_file_opens_a_tab() {
        // A new tab, and home for Win+E, unless the file says otherwise (WINX-05, WINX-07).
        let defaults = Settings::default();
        assert_eq!(
            (defaults.open_in, defaults.win_e_opens),
            (OpenIn::Tab, WinEOpens::Home)
        );
        // Not written while they are the defaults: a 0.6.0 file saves as it did.
        let text = defaults.to_text().expect("the text");
        assert!(
            !text.contains("open_in") && !text.contains("win_e_opens"),
            "{text}"
        );
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (open_in, win_e_opens, names) in [
            (OpenIn::Window, WinEOpens::ThisPc, ("window", "this-pc")),
            (OpenIn::Pane, WinEOpens::Last, ("pane", "last")),
        ] {
            let settings = Settings {
                open_in,
                win_e_opens,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            assert!(
                text.contains(&format!("open_in = \"{}\"", names.0)),
                "{text}"
            );
            assert!(
                text.contains(&format!("win_e_opens = \"{}\"", names.1)),
                "{text}"
            );
            // The keys add no version.
            assert!(
                text.contains(&format!("version = {SETTINGS_VERSION}")),
                "{text}"
            );
            assert_eq!(load(dir.path()), writable(settings));
        }
        // A 0.6.0 file has no such keys: a tab and home, and it loads as it is.
        std::fs::write(
            &file,
            "version = 3\ntheme = \"dark\"\npick_start = \"last\"\n",
        )
        .expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert_eq!(
            (loaded.settings.open_in, loaded.settings.win_e_opens),
            (OpenIn::Tab, WinEOpens::Home)
        );
        assert_eq!(loaded.settings.pick_start, PickStart::Last);
        // A value this version cannot read takes the default, and costs no other key.
        std::fs::write(
            &file,
            "open_in = \"sideways\"\nwin_e_opens = 7\ntheme = \"dark\"\n",
        )
        .expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(
            (loaded.open_in, loaded.win_e_opens),
            (OpenIn::Tab, WinEOpens::Home)
        );
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_new_transfer_settings_round_trip() {
        // Not written while they are the defaults: a 0.11.0 file saves as it did.
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("transfers"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            transfers: TransferSettings {
                verify: Verified::Never,
                verify_with: VerifyWith::Sha256,
                scheduling: Scheduling::InOrder,
                compose_names: true,
            },
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let file = dir.path().join(FILE_NAME);
        let text = std::fs::read_to_string(&file).expect("read");
        let table = "[transfers]\nverify = \"never\"\nverify_with = \"sha256\"\nscheduling = \"in-order\"\ncompose_names = true\n";
        assert!(text.contains(table), "{text}");
        assert_eq!(load(dir.path()), writable(settings));
        // One value this version cannot read costs no other, and neither does a missing one.
        let text =
            "[transfers]\nverify = \"sometimes\"\nscheduling = \"together\"\ncompose_names = 2\n";
        std::fs::write(&file, text).expect("written");
        let expected = TransferSettings {
            scheduling: Scheduling::Together,
            ..TransferSettings::default()
        };
        assert_eq!(load(dir.path()).settings.transfers, expected);
    }

    #[test]
    fn whether_split_names_are_marked_is_kept() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // Not written while it is as usual: a 0.11.0 file saves as it did.
        let usual = Settings::default().to_text().expect("the text");
        assert!(!usual.contains("mark_split_names"), "{usual}");
        let settings = Settings {
            mark_split_names: !MARKS_SPLIT_NAMES,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        for text in ["theme = \"dark\"\n", "mark_split_names = \"some\"\n"] {
            std::fs::write(&file, text).expect("written");
            assert_eq!(
                load(dir.path()).settings.mark_split_names,
                MARKS_SPLIT_NAMES
            );
        }
    }

    #[test]
    fn the_format_settings_round_trip() {
        // Not written while they are the defaults: a 0.11.0 file saves as it did.
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("format"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            format: FormatSettings {
                dates: DateStyle::Iso,
                sizes: SizeStyle::Kib,
            },
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let file = dir.path().join(FILE_NAME);
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(
            text.contains("[format]\ndates = \"iso\"\nsizes = \"kib\"\n"),
            "{text}"
        );
        assert_eq!(load(dir.path()), writable(settings));
        // One value this version cannot read costs no other.
        std::fs::write(&file, "[format]\ndates = \"runes\"\nsizes = \"decimal\"\n")
            .expect("written");
        let expected = FormatSettings {
            sizes: SizeStyle::Decimal,
            ..FormatSettings::default()
        };
        assert_eq!(load(dir.path()).settings.format, expected);
    }

    #[test]
    fn a_file_without_the_table_counts_local_disks() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // Nothing of it is written while it is as at first: an older version's file saves as it did.
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("[sizes]"), "{text}");
        std::fs::write(&file, "theme = \"dark\"\n").expect("written");
        let sizes = load(dir.path()).settings.sizes;
        assert_eq!((sizes.auto, sizes.bars), (AutoSizes::Local, None));

        for (auto, name) in [
            (AutoSizes::Everywhere, "everywhere"),
            (AutoSizes::Off, "off"),
        ] {
            for bars in [false, true] {
                let settings = Settings {
                    sizes: SizeSettings {
                        auto,
                        bars: Some(bars),
                        ..SizeSettings::default()
                    },
                    ..Settings::default()
                };
                settings.save(dir.path()).expect("saved");
                let text = std::fs::read_to_string(&file).expect("read");
                let table = format!("[sizes]\nauto = \"{name}\"\nbars = {bars}\n");
                assert!(text.contains(&table), "{text}");
                assert_eq!(load(dir.path()), writable(settings));
            }
        }

        // One value this version cannot read costs no other, and the keys of a newer one are written back.
        std::fs::write(&file, "[sizes]\nauto = \"moon\"\nbars = false\nunit = 3\n")
            .expect("written");
        let read = load(dir.path()).settings;
        assert_eq!(
            (read.sizes.auto, read.sizes.bars),
            (AutoSizes::Local, Some(false))
        );
        let text = read.to_text().expect("the text");
        assert!(text.contains("[sizes]\nbars = false\nunit = 3\n"), "{text}");
        std::fs::write(&file, "sizes = 7\n").expect("written");
        assert_eq!(load(dir.path()).settings.sizes, SizeSettings::default());
    }

    /// Every version before wrote the width of each column, those nobody touched too.
    #[test]
    fn a_column_of_an_older_version_that_nobody_widened_goes_on_with_the_dates() {
        let entry = FolderViewSettings {
            folder: "file:///a".to_owned(),
            columns: Some(["modified", "size", "created"].map(str::to_owned).to_vec()),
            widths: vec![126, 72, 200],
            ..FolderViewSettings::default()
        };
        let view = entry.stored().view;
        let widths = |view: &FolderView| -> Vec<u32> {
            view.columns.iter().map(ShownColumn::width).collect()
        };
        assert_eq!(widths(&view), [126, 72, 200]);
        let region = rf_platform::Region {
            date: "yyyy-MM-dd".to_owned(),
            time: "a h:mm".to_owned(),
            am: "오전".to_owned(),
            pm: "오후".to_owned(),
            ..rf_platform::Region::default()
        };
        let wider = crate::format::Style::new(FormatSettings::default(), Some(&region));
        crate::format::use_style(wider);
        assert_eq!(widths(&view), [161, 72, 200]);
        // The user can make it as wide as it was, or nearly so: that width is told apart in the file.
        let mut view = view;
        for (width, saved) in [(127, 127), (126, 127), (125, 125)] {
            view.set_width(Column::Modified, width);
            assert_eq!(widths(&view), [width, 72, 200]);
            let mut stored = entry.stored();
            stored.view = view.clone();
            let read = FolderViewSettings::of(&stored).stored().view;
            assert_eq!(widths(&read), [saved, 72, 200]);
        }
        view.set_width(Column::Modified, 161);
        assert_eq!(view.columns[0].width_to_save(), 0);
        crate::format::use_style(crate::format::Style::default());
    }

    #[test]
    fn moves_are_verified_unless_the_user_says_no() {
        use TransferMode::{Copy, Move};
        let verify = |verify, verify_with| {
            let settings = TransferSettings {
                verify,
                verify_with,
                ..TransferSettings::default()
            };
            (settings.verify(Copy), settings.verify(Move))
        };
        let TransferSettings {
            verify: usual,
            verify_with,
            ..
        } = TransferSettings::default();
        assert_eq!(verify(usual, verify_with), (Verify::No, Verify::Xxh3));
        let blake3 = verify(Verified::Always, VerifyWith::Blake3);
        assert_eq!(blake3, (Verify::Blake3, Verify::Blake3));
        let never = verify(Verified::Never, VerifyWith::Sha256);
        assert_eq!(never, (Verify::No, Verify::No));
    }

    #[test]
    fn how_archives_open_round_trips_and_an_older_file_opens_them_here() {
        let usual = Settings::default().archives;
        assert!(usual.open_here && usual.hide_mac_files);
        assert_eq!(usual.options(), rf_archive::Options::default());
        // Not written while they are the defaults: a 0.9.0 file saves as it did.
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("archives"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let settings = Settings {
            archives: ArchiveSettings {
                open_here: false,
                hide_mac_files: false,
                compose_names: !usual.compose_names,
                pack_format: PackFormat::TarXz,
                pack_strength: Strength::Best,
            },
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        // One value this version cannot read costs no other, and neither does a missing one.
        for (text, open_here, hide_mac_files) in [
            ("[archives]\nopen_here = false\n", false, true),
            (
                "[archives]\nopen_here = 7\nhide_mac_files = false\n",
                true,
                false,
            ),
            ("theme = \"dark\"\narchives = \"here\"\n", true, true),
        ] {
            std::fs::write(&file, text).expect("written");
            let expected = ArchiveSettings {
                open_here,
                hide_mac_files,
                ..usual
            };
            assert_eq!(load(dir.path()).settings.archives, expected, "{text}");
        }
    }

    /// Each kind of rule with values of its own, as the file keeps them.
    #[test]
    fn the_rules_of_names_round_trip_and_a_list_with_a_newer_rule_is_left_out_alone() {
        use rf_rename::{Act, Letters, Part, Place};
        let text = |text: &str| text.to_owned();
        let acts = [
            Act::Name {
                text: text("제주 {n:001} \"'\\"),
            },
            Act::Replace {
                find: text("(\\d+)"),
                with: text("$1"),
                regex: true,
                match_case: true,
                first_only: true,
                part: Part::Whole,
            },
            Act::Number {
                start: 10,
                step: 5,
                digits: 4,
                between: text(" "),
                place: Place::At(3),
                per_folder: true,
            },
            Act::Insert {
                text: text("앞"),
                place: Place::Front,
            },
            Act::Remove {
                from: 2,
                count: 3,
                back: true,
            },
            Act::Case {
                to: Letters::Title,
                part: Part::Extension,
            },
            Act::Extension { to: text("jpg") },
            Act::Tidy {
                spaces: false,
                signs: true,
            },
            Act::Compose,
        ];
        let mut rules: Vec<Rule> = acts.into_iter().map(Rule::new).collect();
        rules[2].on = false;
        let written = Settings::default().to_text().expect("the text");
        assert!(!written.contains("rename"), "{written}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let kept = |name: &str| Preset {
            name: name.to_owned(),
            rules: rules.clone(),
        };
        let settings = Settings {
            rename: RenameSettings::new(rules.clone(), vec![kept("여행"), kept("a = [b]")]),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));

        let file = dir.path().join(FILE_NAME);
        let named = |text: &str| {
            Rule::new(Act::Name {
                text: text.to_owned(),
            })
        };
        let lists = "[[rename.last]]\non = true\ndo = \"name\"\ntext = \"a\"\n\
            [[rename.presets]]\nname = \"new\"\n[[rename.presets.rules]]\non = true\ndo = \"later\"\n\
            [[rename.presets]]\nname = \"old\"\n[[rename.presets.rules]]\non = true\ndo = \"name\"\n\
            text = \"b\"\n\
            [[rename.presets]]\nname = \"old\"\nrules = []\n\
            [[rename.presets]]\nname = \" \"\nrules = []\n";
        std::fs::write(&file, lists).expect("written");
        let read = load(dir.path()).settings.rename;
        assert_eq!(read.last, [named("a")]);
        let old = Preset {
            name: "old".to_owned(),
            rules: vec![named("b")],
        };
        assert_eq!(read.presets, [old]);
        // The one of a newer version goes back as it was, and counts.
        let settings = Settings {
            rename: read.clone(),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("the file");
        assert!(
            text.contains("name = \"new\"") && text.contains("do = \"later\""),
            "{text}"
        );
        assert_eq!(load(dir.path()).settings.rename, read);
        let some = vec![kept("a"); MAX_PRESETS - 1];
        assert!(!RenameSettings::new(Vec::new(), some.clone()).is_full());
        let with_unread = RenameSettings {
            presets: some,
            ..read
        };
        assert!(with_unread.is_full());
        for text in ["rename = 3\n", "[rename]\nlast = 1\npresets = 2\n"] {
            std::fs::write(&file, text).expect("written");
            let read = load(dir.path()).settings.rename;
            assert_eq!(read, RenameSettings::default(), "{text}");
        }
    }

    #[test]
    fn the_photo_viewer_s_settings_round_trip_and_an_older_file_leaves_pictures_to_their_app() {
        let usual = Settings::default().photos;
        assert_eq!((usual.on_open, usual.slideshow), (false, 5));
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("photo"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let settings = Settings {
            photos: PhotoSettings {
                on_open: true,
                slideshow: 3,
            },
            photo_window: Some(WindowPlace::new(Some((-1500, 220)), (640, 480))),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let loaded = load(dir.path());
        assert_eq!(loaded, writable(settings));
        assert_eq!(
            loaded.settings.photo_window_place(),
            SavedPlace {
                position: Some((-1500, 220)),
                size: Some((640, 480)),
                maximized: false,
            }
        );
        // A time that is not offered, and what this version cannot read, are the default.
        for (text, on_open, slideshow) in [
            ("[photos]\non_open = true\nslideshow = 10\n", true, 10),
            ("[photos]\non_open = true\nslideshow = 4\n", true, 5),
            ("[photos]\non_open = 1\nslideshow = \"3\"\n", false, 5),
            ("photos = 3\nphoto_window = \"left\"\n", false, 5),
            (
                "[photo_window]\nx = 1\ny = 2\nwidth = 9\nheight = 9\n",
                false,
                5,
            ),
        ] {
            std::fs::write(&file, text).expect("written");
            let settings = load(dir.path()).settings;
            let expected = PhotoSettings { on_open, slideshow };
            assert_eq!(settings.photos, expected, "{text}");
        }
        // Never smaller than the window can be.
        assert_eq!(
            load(dir.path()).settings.photo_window_place().size,
            Some(MIN_VIEWER_WINDOW)
        );
    }

    #[test]
    fn the_text_viewer_s_settings_round_trip_and_an_older_file_wraps_at_the_usual_size() {
        let usual = Settings::default().text;
        assert_eq!((usual.wrap, usual.zoom), (true, 100));
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("[text"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            text: TextSettings {
                wrap: false,
                zoom: 150,
            },
            text_window: Some(WindowPlace::new(Some((40, 60)), (800, 500))),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let loaded = load(dir.path());
        assert_eq!(loaded, writable(settings));
        let place = loaded.settings.text_window_place();
        assert_eq!(
            (place.position, place.size),
            (Some((40, 60)), Some((800, 500)))
        );
        // What this version cannot read, or does not offer, is the default.
        for (text, wrap, zoom) in [
            ("[text]\nwrap = false\nzoom = 90\n", false, 90),
            ("[text]\nwrap = false\nzoom = 4000\n", false, 100),
            ("[text]\nwrap = 3\nzoom = \"90\"\n", true, 100),
            ("text = 3\ntext_window = \"left\"\n", true, 100),
        ] {
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            let settings = load(dir.path()).settings;
            assert_eq!(settings.text, TextSettings { wrap, zoom }, "{text}");
        }
    }

    #[test]
    fn how_loud_a_sound_plays_round_trips_and_an_older_file_plays_it_as_it_is() {
        let usual = Settings::default().media;
        assert_eq!((usual.volume, usual.muted), (100, false));
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("[media"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            media: MediaSettings {
                volume: 30,
                muted: true,
            },
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        // What this version cannot read is the default.
        for (text, volume, muted) in [
            ("[media]\nvolume = 0\nmuted = true\n", 0, true),
            ("[media]\nvolume = 101\n", 100, false),
            ("[media]\nvolume = -1\nmuted = 1\n", 100, false),
            ("[media]\nvolume = \"loud\"\nmuted = true\n", 100, true),
            ("media = 3\n", 100, false),
        ] {
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            let settings = load(dir.path()).settings;
            assert_eq!(settings.media, MediaSettings { volume, muted }, "{text}");
        }
    }

    #[test]
    fn the_pdf_viewer_s_settings_round_trip_and_an_older_file_shows_pages_as_wide_as_the_window() {
        let usual = PdfSettings {
            zoom: PdfZoom::Width,
            two_pages: false,
            side: false,
        };
        assert_eq!(Settings::default().pdf, usual);
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("[pdf"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        for zoom in [PdfZoom::Width, PdfZoom::Page, PdfZoom::Percent(135)] {
            let settings = Settings {
                pdf: PdfSettings {
                    zoom,
                    two_pages: true,
                    side: true,
                },
                pdf_window: Some(WindowPlace::new(Some((40, 60)), (800, 500))),
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let loaded = load(dir.path());
            assert_eq!(loaded, writable(settings));
            let place = loaded.settings.pdf_window_place();
            assert_eq!(
                (place.position, place.size),
                (Some((40, 60)), Some((800, 500)))
            );
        }
        // What this version cannot read, or does not offer, is the default.
        for (text, zoom, two_pages) in [
            (
                "[pdf]\nzoom = 90\ntwo_pages = true\n",
                PdfZoom::Percent(90),
                true,
            ),
            (
                "[pdf]\nzoom = \"page\"\ntwo_pages = 3\n",
                PdfZoom::Page,
                false,
            ),
            ("[pdf]\nzoom = 9\ntwo_pages = true\n", PdfZoom::Width, true),
            ("[pdf]\nzoom = 801\n", PdfZoom::Width, false),
            ("[pdf]\nzoom = -5\n", PdfZoom::Width, false),
            ("[pdf]\nzoom = 1.5\n", PdfZoom::Width, false),
            ("[pdf]\nzoom = \"tall\"\n", PdfZoom::Width, false),
            ("pdf = 3\npdf_window = \"left\"\n", PdfZoom::Width, false),
        ] {
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            let expected = PdfSettings {
                zoom,
                two_pages,
                side: false,
            };
            assert_eq!(load(dir.path()).settings.pdf, expected, "{text}");
        }
    }

    #[test]
    fn the_explorer_replacement_round_trips_and_an_older_file_has_it_off() {
        // Off, Win+E off and Shift, unless the file says otherwise (WINX-01, WINX-07, WINX-08).
        let defaults = Settings::default();
        assert_eq!(
            (
                defaults.replace_explorer,
                defaults.win_e,
                defaults.escape_key
            ),
            (false, false, EscapeKey::Shift)
        );
        // Not written while they are the defaults: a 0.6.0 file saves as it did.
        let text = defaults.to_text().expect("the text");
        for key in ["replace_explorer", "win_e =", "escape_key"] {
            assert!(!text.contains(key), "{key}: {text}");
        }
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (escape_key, name) in [
            (EscapeKey::Ctrl, "ctrl"),
            (EscapeKey::Alt, "alt"),
            (EscapeKey::None, "none"),
        ] {
            let settings = Settings {
                replace_explorer: true,
                win_e: true,
                escape_key,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            let text = std::fs::read_to_string(&file).expect("read");
            for line in [
                "replace_explorer = true".to_owned(),
                "win_e = true".to_owned(),
                format!("escape_key = \"{name}\""),
                format!("version = {SETTINGS_VERSION}"),
            ] {
                assert!(text.contains(&line), "{line}: {text}");
            }
            assert_eq!(escape_key.arg(), name);
            assert_eq!(load(dir.path()), writable(settings));
        }
        // A 0.6.0 file has no such keys: off, and it loads as it is.
        std::fs::write(&file, "version = 3\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert_eq!(
            (
                loaded.settings.replace_explorer,
                loaded.settings.win_e,
                loaded.settings.escape_key
            ),
            (false, false, EscapeKey::Shift)
        );
        // A value this version cannot read takes the default, and costs no other key.
        std::fs::write(
            &file,
            "replace_explorer = \"yes\"\nwin_e = 1\nescape_key = \"win\"\ntheme = \"dark\"\n",
        )
        .expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(
            (loaded.replace_explorer, loaded.win_e, loaded.escape_key),
            (false, false, EscapeKey::Shift)
        );
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_resident_mode_round_trips_and_an_older_file_has_it_off() {
        // Off unless the file says otherwise (WINX-04), and not written while off.
        let defaults = Settings::default();
        assert!(!defaults.resident);
        let text = defaults.to_text().expect("the text");
        assert!(!text.contains("resident"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            resident: true,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let file = dir.path().join(FILE_NAME);
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("resident = true"), "{text}");
        assert_eq!(load(dir.path()), writable(settings));
        // A 0.7.3 file has no such key; a value this version cannot read is off, and costs no
        // other key.
        for line in ["", "resident = \"yes\"\n"] {
            std::fs::write(&file, format!("version = 3\n{line}theme = \"dark\"\n"))
                .expect("written");
            let loaded = load(dir.path());
            assert!(loaded.backup.is_none() && loaded.writable);
            assert!(!loaded.settings.resident);
            assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        }
    }

    #[test]
    fn the_file_viewer_round_trips_and_an_older_file_has_it_off() {
        let text = Settings::default().to_text().expect("the text");
        assert!(!text.contains("file_viewer"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            file_viewer: true,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        for line in ["", "file_viewer = \"yes\"\n"] {
            let text = format!("version = 3\n{line}theme = \"dark\"\n");
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            let loaded = load(dir.path());
            assert!(loaded.backup.is_none() && !loaded.settings.file_viewer);
            assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        }
    }

    #[test]
    fn checking_for_updates_round_trips_and_an_older_file_has_it_on() {
        // On unless the file says otherwise, and not written while on: a 0.6.0 file saves as it
        // did.
        let defaults = Settings::default();
        assert!(defaults.check_updates);
        let text = defaults.to_text().expect("the text");
        assert!(!text.contains("check_updates"), "{text}");
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let settings = Settings {
            check_updates: false,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        for line in [
            "check_updates = false".to_owned(),
            format!("version = {SETTINGS_VERSION}"),
        ] {
            assert!(text.contains(&line), "{line}: {text}");
        }
        assert_eq!(load(dir.path()), writable(settings));
        // A 0.6.0 file has no such key: on, and it loads as it is.
        std::fs::write(&file, "version = 3\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert!(loaded.settings.check_updates);
        // A value this version cannot read is on, and costs no other key.
        std::fs::write(&file, "check_updates = \"no\"\ntheme = \"dark\"\n").expect("written");
        let loaded = load(dir.path()).settings;
        assert!(loaded.check_updates);
        assert_eq!(loaded.theme, ThemeChoice::Dark);
    }

    #[test]
    fn the_job_panel_s_place_round_trips_and_an_older_file_keeps_it_under_the_panes() {
        // Under the panes unless the file says otherwise, as the demos before had it.
        let defaults = Settings::default();
        assert!(!first(&defaults).layout.jobs_window);
        assert!(!first(&defaults).session().layout.jobs_window);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // While it is there the key is not written: the file reads as 0.4.0 wrote it.
        defaults.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(!text.contains("jobs_window"), "{text}");

        // In a window of its own: the layout keeps it, and a start gives it back.
        let mut session = first(&defaults).session();
        session.layout.jobs_window = true;
        let mut settings = defaults.clone();
        first_mut(&mut settings).set_session(&session);
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("[windows.layout]"), "{text}");
        assert!(text.contains("jobs_window = true"), "{text}");
        // The key adds no version: the file is still the version it was.
        assert!(
            text.contains(&format!("version = {SETTINGS_VERSION}")),
            "{text}"
        );
        assert_eq!(SETTINGS_VERSION, 3);
        let loaded = load(dir.path());
        assert_eq!(loaded, writable(settings));
        assert!(first(&loaded.settings).session().layout.jobs_window);
        // Back under the panes, the key goes again.
        let mut docked = loaded.settings;
        session.layout.jobs_window = false;
        first_mut(&mut docked).set_session(&session);
        assert!(!docked.to_text().expect("text").contains("jobs_window"));

        // A 0.4.0 file, which has its version and no such key, loads as it is.
        std::fs::write(
            &file,
            "version = 1\ntheme = \"dark\"\n\n[layout]\nhide_tree = true\npreview = true\n",
        )
        .expect("written");
        let loaded = load(dir.path());
        assert!(loaded.backup.is_none() && loaded.writable);
        assert_eq!(loaded.settings.version, 3);
        let layout = first(&loaded.settings).session().layout;
        assert!(!layout.jobs_window && layout.preview);
        assert_eq!(layout.tree, TreeMode::Hidden);
        // A value this version cannot read is the panel under the panes, and costs no other
        // key of the layout.
        std::fs::write(&file, "[layout]\njobs_window = \"left\"\nstacked = true\n")
            .expect("written");
        let layout = first(&load(dir.path()).settings).session().layout;
        assert!(!layout.jobs_window && layout.stacked);
    }

    #[test]
    fn favorites_and_recent_folders_are_kept_and_older_files_lack_them() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let defaults = Settings::default();
        assert!(defaults.favorites.is_empty() && defaults.recent_folders.is_empty());
        assert!(!defaults.recent_folded && !defaults.labels_folded);
        // Nothing of them is written until the user has something to keep.
        let text = defaults.to_text().expect("text");
        assert!(
            !text.contains("favorites") && !text.contains("_folded"),
            "{text}"
        );

        let work = folder(dir.path(), "work");
        let settings = Settings {
            favorites: vec![
                Favorite::new("작업", &work),
                Favorite::new("사진 \"원본\"", &folder(dir.path(), "설계 문서")),
            ],
            recent_folders: vec![work.to_uri()],
            recent_folded: true,
            labels_folded: true,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("[[favorites]]"), "{text}");
        assert!(text.contains("recent_folded = true"), "{text}");
        assert!(text.contains("labels_folded = true"), "{text}");
        let loaded = load(dir.path());
        assert_eq!(loaded, writable(settings));
        assert_eq!(loaded.settings.favorites[0].folder(), Some(work.clone()));
        assert_eq!(loaded.settings.recent_visits(), [work]);

        // A file of the demos before has neither: the sidebar shows the known folders, no
        // recent folder, and the group open.
        std::fs::write(&file, "theme = \"dark\"\n").expect("written");
        let older = load(dir.path()).settings;
        assert!(older.favorites.is_empty() && older.recent_folders.is_empty());
        assert!(!older.recent_folded && !older.labels_folded);
        // Values this version cannot read cost only themselves: an entry that is no table or
        // names no folder is left out, the rest stays.
        let ok = toml_string(&folder(dir.path(), "ok").to_uri());
        let text = format!(
            "recent_folders = 5\nrecent_folded = \"yes\"\nlabels_folded = 3\n\
             favorites = [3, {{ name = \"비었음\" }}, {{ name = 7, path = {ok} }}, \
             {{ name = \"좋음\", path = {ok} }}]\n"
        );
        std::fs::write(&file, text).expect("written");
        let loaded = load(dir.path()).settings;
        assert!(loaded.recent_folders.is_empty() && !loaded.recent_folded);
        assert!(!loaded.labels_folded);
        assert_eq!(
            loaded.favorites,
            [
                Favorite {
                    name: String::new(),
                    path: folder(dir.path(), "ok").to_uri()
                },
                Favorite::new("좋음", &folder(dir.path(), "ok")),
            ]
        );
        // A key of another kind altogether is none.
        std::fs::write(&file, "favorites = \"x\"\n").expect("written");
        assert_eq!(load(dir.path()).settings.favorites, []);
        // A list the user emptied is kept as emptied, not as none.
        let emptied = Settings {
            favorites_emptied: true,
            ..Settings::default()
        };
        emptied.save(dir.path()).expect("saved");
        assert!(load(dir.path()).settings.favorites_emptied);
        assert!(!Settings::default().favorites_emptied);
    }

    #[test]
    fn thumbnails_show_unless_the_file_says_otherwise() {
        assert!(Settings::default().show_thumbnails);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let settings = Settings {
            show_thumbnails: false,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("show_thumbnails = false"), "{text}");
        assert_eq!(load(dir.path()), writable(settings));
        // The demos before had no such key: thumbnails show.
        std::fs::write(&file, "theme = \"dark\"\n").expect("written");
        assert!(load(dir.path()).settings.show_thumbnails);
        // Nor does a value this version cannot read cost them.
        std::fs::write(&file, "show_thumbnails = \"no\"\n").expect("written");
        assert!(load(dir.path()).settings.show_thumbnails);
    }

    #[test]
    fn the_systems_icons_show_unless_the_file_says_otherwise() {
        assert!(Settings::default().system_icons);
        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            system_icons: false,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        // The versions before had no such key, and a value that cannot be read is none.
        for text in ["theme = \"dark\"\n", "system_icons = 3\n"] {
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            assert!(load(dir.path()).settings.system_icons, "{text}");
        }
    }

    #[test]
    fn long_presses_and_checkboxes_round_trip_and_old_files_lack_them() {
        let defaults = Settings::default();
        assert!(defaults.long_press);
        assert_eq!(defaults.long_press_ms, 500);
        assert!(!defaults.checkbox_select);
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let settings = Settings {
            long_press: false,
            long_press_ms: 1200,
            checkbox_select: true,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(text.contains("long_press = false"), "{text}");
        assert!(text.contains("long_press_ms = 1200"), "{text}");
        assert!(text.contains("checkbox_select = true"), "{text}");
        assert_eq!(load(dir.path()), writable(settings));
        // The demos before had none of the keys: the defaults.
        std::fs::write(&file, "theme = \"dark\"\n").expect("written");
        let old = load(dir.path()).settings;
        assert!(old.long_press);
        assert_eq!(old.long_press_ms, 500);
        assert!(!old.checkbox_select);
    }

    #[test]
    fn a_long_press_time_is_brought_into_its_range_and_odd_values_take_the_default() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for (text, want) in [
            ("long_press_ms = 100\n", 300),
            ("long_press_ms = 99999\n", 1500),
            ("long_press_ms = -5\n", 300),
            ("long_press_ms = 800\n", 800),
            ("long_press_ms = \"slow\"\n", 500),
            ("long_press_ms = 400.5\n", 500),
            ("long_press = \"yes\"\ncheckbox_select = 1\n", 500),
        ] {
            std::fs::write(&file, text).expect("written");
            let loaded = load(dir.path()).settings;
            assert_eq!(loaded.long_press_ms, want, "{text}");
            assert!(loaded.long_press, "{text}");
            assert!(!loaded.checkbox_select, "{text}");
        }
    }

    #[test]
    fn keys_a_file_lacks_take_their_defaults() {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(dir.path().join(FILE_NAME), "theme = \"light\"\n").expect("written");
        let loaded = load(dir.path());
        assert!(loaded.writable);
        assert_eq!(loaded.settings.theme, ThemeChoice::Light);
        assert!(!first(&loaded.settings).show_hidden);
        assert_eq!(first(&loaded.settings).session(), Session::default());
    }

    #[test]
    fn folder_views_round_trip_without_their_defaults() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let mut settings = Settings::default();
        settings.set_views(&odd_views(dir.path()));
        let text = settings.to_text().expect("text");
        settings.save(dir.path()).expect("saved");

        let views = load(dir.path()).settings.views();
        assert_eq!(views, odd_views(dir.path()));
        // The one used last comes last.
        let order: Vec<&str> = views.entries().map(|entry| entry.folder.as_str()).collect();
        let uri = |name: &str| folder(dir.path(), name).to_uri();
        assert_eq!(order, [uri("a"), uri("사진"), uri("c"), uri("노래")]);
        // A view keeps only what differs from the default view: a's has its mode alone.
        let a = &settings.folder_views[0];
        assert_eq!(a.mode, "large-icons");
        assert_eq!((a.columns.as_ref(), a.sort.as_str()), (None, ""));
        assert!(
            !text.contains("folders_first") && !text.contains("then_descending"),
            "{text}"
        );
        let c = &settings.folder_views[2];
        assert_eq!(
            c.columns.as_deref(),
            Some(
                [
                    "attributes".to_owned(),
                    "size".to_owned(),
                    "modified".to_owned(),
                    "created".to_owned()
                ]
                .as_slice()
            )
        );
        assert_eq!(
            c.widths,
            [0, 88, 0, 0],
            "0 for a column as wide as it starts"
        );
        assert_eq!(
            (c.sort.as_str(), c.descending, c.then.as_str(), c.mixed),
            ("modified", true, "extension", true)
        );
        // The columns of what is in the files.
        let told = &settings.folder_views[3];
        let columns = [
            "size",
            "modified",
            "kind",
            "dimensions",
            "taken",
            "length",
            "artist",
            "album",
            "pages",
        ];
        assert_eq!(
            told.columns.as_deref(),
            Some(columns.map(str::to_owned).as_slice())
        );
        assert_eq!(
            (told.sort.as_str(), told.then.as_str()),
            ("artist", "album")
        );
        // No views, no table: the file reads as the first demo's did.
        settings.set_views(&ViewStore::default());
        assert!(!settings.to_text().expect("text").contains("folder_views"));
    }

    #[test]
    fn folder_views_of_a_newer_version_fall_back_one_key_at_a_time() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        let b = toml_string(&folder(dir.path(), "b").to_uri());
        let text = format!(
            "theme = \"dark\"\n\n[[folder_views]]\nfolder = {a}\nmode = \"gallery\"\n\
             columns = [\"size\", \"stars\", \"kind\", \"name\", \"size\"]\n\
             widths = [5000, 90, 0]\nsort = \"rating\"\ndescending = true\nthen = \"kind\"\n\
             zoom = 2\n\n[[folder_views]]\nfolder = {b}\nmode = 7\nsubfolders = \"yes\"\n\
             mixed = true\n"
        );
        std::fs::write(dir.path().join(FILE_NAME), &text).expect("written");

        let settings = load(dir.path()).settings;
        assert_eq!(settings.theme, ThemeChoice::Dark);
        let views = settings.views();
        let first = views.own(&folder(dir.path(), "a")).expect("a's view");
        // A mode it does not know: 자세히. A column it does not know is left out, and so is the
        // name and a column twice; a width past the most is the most, and 0 the default.
        assert_eq!(first.view.mode, ViewMode::Details);
        let columns: Vec<(Column, u32)> = first
            .view
            .columns
            .iter()
            .map(|shown| (shown.column, shown.width()))
            .collect();
        assert_eq!(
            columns,
            [(Column::Size, MAX_COLUMN_WIDTH), (Column::Kind, 104)]
        );
        // A key it does not know: the name, in the direction given; the second key stays.
        assert_eq!(first.view.sort.primary.key, rf_vfs::SortKey::Name);
        assert_eq!(first.view.sort.primary.order, SortOrder::Descending);
        assert_eq!(
            first.view.sort.secondary.map(|by| by.key),
            Some(rf_vfs::SortKey::Kind)
        );
        assert_eq!(
            first.extra.get("zoom"),
            Some(&toml::Value::Integer(2)),
            "a key of a newer version stays"
        );
        let second = views.own(&folder(dir.path(), "b")).expect("b's view");
        assert_eq!(second.view.mode, ViewMode::Details);
        assert!(!second.subfolders);
        assert!(!second.view.sort.folders_first);
        // Written back, the newer key stays, and so do the values this version did not know.
        let mut again = settings.clone();
        again.set_views(&views);
        let written = again.to_text().expect("text");
        assert!(written.contains("zoom = 2"));
        let entry = &again.folder_views[0];
        assert_eq!(entry.mode, "gallery");
        assert_eq!(
            entry.columns.as_deref(),
            Some(&["size".to_owned(), "kind".to_owned(), "stars".to_owned()][..]),
            "the unknown column after the known ones"
        );
        assert_eq!(entry.widths, [MAX_COLUMN_WIDTH, 0, 90]);
        assert_eq!(entry.sort, "rating");
        assert!(entry.descending);
        assert_eq!(entry.then, "kind");
        // Read back, the same view and the same unknown values.
        let read = FolderViewSettings::stored(entry);
        assert_eq!(read.view, first.view);
        assert_eq!(read.unknown, first.unknown);

        // A table that is no list, and entries that are no tables, leave no views.
        for broken in [
            "folder_views = 5\n",
            "folder_views = [1, \"x\"]\n",
            "[folder_views]\nfolder = \"x\"\n",
        ] {
            std::fs::write(dir.path().join(FILE_NAME), broken).expect("written");
            let loaded = load(dir.path());
            assert!(loaded.writable, "{broken}");
            assert!(loaded.settings.views().is_empty(), "{broken}");
        }
    }

    #[test]
    fn a_settings_file_with_the_new_columns_reads_in_the_old_way() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let mut views = ViewStore::default();
        let mut view = FolderView::default();
        view.toggle_column(Column::Label);
        view.toggle_column(Column::Tags);
        view.set_width(Column::Tags, 200);
        view.sort_by(rf_vfs::SortKey::Label, false);
        view.sort_by(rf_vfs::SortKey::Tags, true);
        views.remember(&folder(dir.path(), "a"), view);
        let mut settings = Settings::default();
        settings.set_views(&views);
        let text = settings.to_text().expect("text");
        // The file is of the same version: one that does not know the columns leaves them out, and writes
        // them back.
        assert!(text.contains(&format!("version = {SETTINGS_VERSION}\n")));
        std::fs::write(dir.path().join(FILE_NAME), &text).expect("written");
        let read = load(dir.path());
        assert!(read.writable);
        let own = read.settings.views();
        let own = own.own(&folder(dir.path(), "a")).expect("its view");
        assert_eq!(own.view, view_of(&views, dir.path()));
        let entry = &read.settings.folder_views[0];
        assert_eq!(
            entry.columns.as_deref(),
            Some(
                ["size", "modified", "kind", "label", "tags"]
                    .map(str::to_owned)
                    .as_slice()
            )
        );
        assert_eq!(entry.widths, [0, 0, 0, 0, 200]);
        assert_eq!(
            (entry.sort.as_str(), entry.then.as_str()),
            ("label", "tags")
        );

        // Among columns that this version does not know, which stay as they were.
        let mut newer = read.settings.clone();
        let entry = &mut newer.folder_views[0];
        let columns = entry.columns.as_mut().expect("its columns");
        columns.insert(3, "stars".to_owned());
        entry.widths.insert(3, 77);
        newer.save(dir.path()).expect("saved");
        let read = load(dir.path()).settings;
        let views = read.views();
        assert_eq!(view_of(&views, dir.path()), own.view);
        let mut again = read.clone();
        again.set_views(&views);
        let entry = &again.folder_views[0];
        let columns = ["size", "modified", "kind", "label", "tags", "stars"];
        assert_eq!(
            entry.columns.as_deref(),
            Some(columns.map(str::to_owned).as_slice())
        );
        assert_eq!(entry.widths, [0, 0, 0, 0, 200, 77]);
    }

    fn view_of(views: &ViewStore, dir: &Path) -> FolderView {
        let own = views.own(&folder(dir, "a")).expect("its view");
        own.view.clone()
    }

    #[test]
    fn a_file_with_more_views_than_kept_keeps_the_ones_used_last() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let many = crate::state::MAX_FOLDER_VIEWS + 5;
        let settings = Settings {
            folder_views: (0..many)
                .map(|i| FolderViewSettings {
                    folder: folder(dir.path(), &format!("f{i}")).to_uri(),
                    mode: "list".to_owned(),
                    ..FolderViewSettings::default()
                })
                .collect(),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let views = load(dir.path()).settings.views();
        assert_eq!(views.len(), crate::state::MAX_FOLDER_VIEWS);
        assert!(views.own(&folder(dir.path(), "f4")).is_none());
        assert!(views.own(&folder(dir.path(), "f5")).is_some());
        assert!(
            views
                .own(&folder(dir.path(), &format!("f{}", many - 1)))
                .is_some()
        );
    }

    #[test]
    fn a_file_of_the_first_demo_opens_with_the_default_layout() {
        // As the first demo wrote it: no layout.
        let dir = tempfile::tempdir().expect("a temp dir");
        let a = folder(dir.path(), "a");
        let c = folder(dir.path(), "c");
        let (qa, qc) = (toml_string(&a.to_uri()), toml_string(&c.to_uri()));
        let text = format!(
            "theme = \"dark\"\nshow_hidden = true\nwindow = [1500, 900]\nactive_pane = 1\n\
             recent_targets = [{qc}]\n\n[[panes]]\ntabs = [{qa}, {qc}]\nactive = 1\n\n\
             [[panes]]\ntabs = [{qc}]\nactive = 0\n"
        );
        std::fs::write(dir.path().join(FILE_NAME), &text).expect("written");

        let loaded = load(dir.path());

        assert!(loaded.writable);
        let settings = loaded.settings;
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(first(&settings).window_size(), Some((1500, 900)));
        assert_eq!(settings.recent(), std::slice::from_ref(&c));
        assert!(settings.extra.is_empty());
        let session = first(&settings).session();
        // The tabs in their order, none of them pinned.
        assert_eq!(session.panes[0].tabs, [a.clone(), c.clone()]);
        assert_eq!(session.panes[0].active, 1);
        assert_eq!(session.panes[0].pinned, Vec::<bool>::new());
        assert_eq!(session.panes[1].pinned, Vec::<bool>::new());
        assert_eq!(session.active_pane, 1);
        assert!(session.show_hidden);
        // The extensions show, as they did then.
        assert!(!session.hide_extensions);
        assert_eq!(session.layout, Layout::default());
        assert!(settings.views().is_empty());

        // Saved again with another layout, it keeps the rest as it was.
        let mut changed = session.clone();
        changed.layout = odd_layout();
        let mut saved = settings.clone();
        first_mut(&mut saved).set_session(&changed);
        saved.save(dir.path()).expect("saved");
        let again = load(dir.path()).settings;
        assert_eq!(first(&again).session(), changed);
        assert_eq!(again.theme, ThemeChoice::Dark);
        assert_eq!(again.recent(), [c]);
    }

    #[test]
    fn layout_values_of_a_newer_version_fall_back_one_key_at_a_time() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        std::fs::write(
            &file,
            "[layout]\nsingle_pane = \"maybe\"\nstacked = true\nsplit = 7.5\nhide_tree = 1\n\
             preview = true\ngrid = \"2x2\"\n",
        )
        .expect("written");

        let settings = load(dir.path()).settings;

        let layout = first(&settings).session().layout;
        assert!(layout.dual, "a value it cannot read keeps two panes");
        assert!(layout.stacked);
        assert!((layout.share() - 0.9).abs() < 1e-6, "{}", layout.share());
        assert_eq!(layout.tree, TreeMode::Shared, "a flag that is no flag");
        assert!(layout.preview);
        // The key of a newer version stays, and is written back.
        let text = settings.to_text().expect("text");
        assert!(text.contains("grid = \"2x2\""), "{text}");

        // A share that is no number is an even one; a layout that is no table, the default.
        std::fs::write(&file, "[layout]\nsplit = nan\nstacked = true\n").expect("written");
        let layout = first(&load(dir.path()).settings).session().layout;
        assert!(layout.stacked);
        assert!((layout.share() - 0.5).abs() < 1e-6);
        std::fs::write(&file, "layout = 5\ntheme = \"light\"\n").expect("written");
        let settings = load(dir.path()).settings;
        assert_eq!(settings.theme, ThemeChoice::Light);
        assert_eq!(first(&settings).session().layout, Layout::default());
    }

    #[test]
    fn pinned_tabs_are_kept_by_their_folders() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (a, b) = (folder(dir.path(), "a"), folder(dir.path(), "b"));
        let (qa, qb) = (toml_string(&a.to_uri()), toml_string(&b.to_uri()));
        let session = |tabs: &[&VPath], pinned: Vec<bool>| Session {
            panes: [
                SessionPane {
                    tabs: tabs.iter().map(|&path| path.clone()).collect(),
                    active: 0,
                    pinned,
                },
                SessionPane::default(),
            ],
            ..Session::default()
        };
        // The folder of each pinned tab.
        let mut settings = Settings::default();
        first_mut(&mut settings).set_session(&session(&[&a, &b], vec![false, true]));
        let text = settings.to_text().expect("text");
        assert!(text.contains(&format!("pinned = [{qb}]")), "{text}");
        settings.save(dir.path()).expect("saved");
        assert_eq!(
            first(&load(dir.path()).settings).session(),
            session(&[&a, &b], vec![false, true])
        );
        // Nothing pinned, nothing written: the file reads as the first demo's did.
        first_mut(&mut settings).set_session(&session(&[&a, &b], Vec::new()));
        assert!(!settings.to_text().expect("text").contains("pinned"));

        // The first demo, run in between, kept the pins as they were and wrote the tabs in
        // another order: the pins stay on their folders' tabs.
        let read = |text: String| {
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            first(&load(dir.path()).settings).session().panes[0].clone()
        };
        let pane = read(format!("[[panes]]\ntabs = [{qb}, {qa}]\npinned = [{qb}]\n"));
        assert_eq!(pane.tabs, [b.clone(), a.clone()]);
        assert_eq!(pane.pinned, [true]);
        let pane = read(format!("[[panes]]\ntabs = [{qa}, {qb}]\npinned = [{qb}]\n"));
        assert_eq!(pane.pinned, [false, true]);
        // One pin for each entry, on the first tab at its folder not pinned yet; a pin whose
        // folder no tab shows any more pins nothing.
        let qc = toml_string(&folder(dir.path(), "c").to_uri());
        let pane = read(format!(
            "[[panes]]\ntabs = [{qa}, {qb}, {qa}]\npinned = [{qa}, {qc}]\n"
        ));
        assert_eq!(pane.pinned, [true]);
        let pane = read(format!(
            "[[panes]]\ntabs = [{qa}, {qb}, {qa}]\npinned = [{qa}, {qa}]\n"
        ));
        assert_eq!(pane.pinned, [true, false, true]);
        // Pins of a newer version that are no list of folders pin nothing; the tabs stay.
        let pane = read(format!(
            "[[panes]]\ntabs = [{qa}, {qb}]\npinned = [true, false]\nactive = 1\n"
        ));
        assert_eq!(pane.tabs, [a.clone(), b.clone()]);
        assert_eq!(pane.active, 1);
        assert_eq!(pane.pinned, Vec::<bool>::new());

        // A tab this version cannot read keeps its pin, after the others.
        let mut stored = one_window(WindowSession {
            panes: vec![PaneSettings {
                tabs: vec!["cloud+new://x".to_owned(), a.to_uri(), b.to_uri()],
                pinned: vec!["cloud+new://x".to_owned(), b.to_uri()],
                ..PaneSettings::default()
            }],
            ..WindowSession::default()
        });
        let read = first(&stored).session();
        assert_eq!(read.panes[0].tabs, [a.clone(), b.clone()]);
        assert_eq!(read.panes[0].pinned, [false, true]);
        first_mut(&mut stored).set_session(&read);
        assert_eq!(
            first(&stored).panes[0].tabs,
            [a.to_uri(), b.to_uri(), "cloud+new://x".to_owned()]
        );
        assert_eq!(
            first(&stored).panes[0].pinned,
            [b.to_uri(), "cloud+new://x".to_owned()]
        );
    }

    /// `text` as a TOML string, quoted and escaped: a Windows path's `\` would otherwise
    /// start an escape, which makes the file one that does not parse.
    fn toml_string(text: &str) -> String {
        toml::Value::String(text.to_owned()).to_string()
    }

    #[test]
    fn windows_folders_round_trip_on_every_system() {
        // A file saved on Windows holds a `\` in every folder; it reads back as it was written.
        let dir = tempfile::tempdir().expect("a temp dir");
        let folders = [r"local:C:\Users\me\설계 문서", r"local:\\srv\share\"];
        let settings = Settings {
            recent_targets: folders.map(str::to_owned).to_vec(),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()), writable(settings));
        // So does a file the tests write by hand with `toml_string`.
        let text = format!("recent_targets = [{}]\n", toml_string(folders[0]));
        std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
        assert_eq!(load(dir.path()).settings.recent_targets, [folders[0]]);
    }

    #[test]
    fn values_of_a_newer_version_fall_back_one_key_at_a_time() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let a = folder(dir.path(), "a").to_uri();
        let quoted = toml_string(&a);
        let text = format!(
            "theme = \"sepia\"\nshow_hidden = 3\nwindow = \"big\"\nactive_pane = 1\n\
             recent_targets = [{quoted}]\npanes = [{{ tabs = [{quoted}], active = \"x\" }}, 5, \
             {{ tabs = [{quoted}], layout = \"grid\" }}]\n"
        );
        std::fs::write(dir.path().join(FILE_NAME), &text).expect("written");

        let loaded = load(dir.path());

        assert!(loaded.writable);
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        let settings = loaded.settings;
        assert_eq!(settings.theme, ThemeChoice::Glow);
        assert!(!first(&settings).show_hidden);
        assert_eq!(first(&settings).window, None);
        assert_eq!(first(&settings).active_pane, 1);
        assert_eq!(settings.recent_targets, std::slice::from_ref(&a));
        assert_eq!(first(&settings).panes.len(), 3, "a third pane is kept");
        assert_eq!(first(&settings).panes[0].tabs, std::slice::from_ref(&a));
        assert_eq!(first(&settings).panes[0].active, 0);
        assert_eq!(first(&settings).panes[1], PaneSettings::default());
        assert_eq!(
            first(&settings).panes[2].extra.get("layout"),
            Some(&toml::Value::String("grid".to_owned()))
        );
        // A file with one pane, or none, opens the other with its default.
        std::fs::write(
            dir.path().join(FILE_NAME),
            format!("[[panes]]\ntabs = [{quoted}]\n"),
        )
        .expect("written");
        let session = first(&load(dir.path()).settings).session();
        assert_eq!(session.panes[0].tabs.len(), 1);
        assert_eq!(session.panes[1], SessionPane::default());
    }

    #[test]
    fn tabs_this_version_cannot_read_stay_in_the_file() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let a = folder(dir.path(), "a");
        let b = folder(dir.path(), "b");
        let mut settings = one_window(WindowSession {
            panes: vec![
                PaneSettings {
                    tabs: vec![a.to_uri(), "cloud+new://x/y".to_owned(), b.to_uri()],
                    active: 2,
                    ..PaneSettings::default()
                },
                PaneSettings {
                    tabs: vec!["nonsense".to_owned(), a.to_uri()],
                    active: 0,
                    ..PaneSettings::default()
                },
            ],
            active_pane: 5,
            ..WindowSession::default()
        });

        let session = first(&settings).session();

        assert_eq!(session.panes[0].tabs, [a.clone(), b.clone()]);
        assert_eq!(session.panes[0].active, 1, "the same tab still shows");
        assert_eq!(session.panes[1].tabs, std::slice::from_ref(&a));
        assert_eq!(session.panes[1].active, 0, "the first one shows");
        assert_eq!(session.active_pane, 1);

        // Saving the session back keeps them, after the tabs that open; twice too.
        first_mut(&mut settings).set_session(&session);
        first_mut(&mut settings).set_session(&session);
        assert_eq!(
            first(&settings).panes[0].tabs,
            [a.to_uri(), b.to_uri(), "cloud+new://x/y".to_owned()]
        );
        assert_eq!(first(&settings).panes[0].active, 1);
        assert_eq!(
            first(&settings).panes[1].tabs,
            [a.to_uri(), "nonsense".to_owned()]
        );
    }

    #[test]
    fn a_file_without_a_version_is_version_zero_and_upgraded_by_the_next_save() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let old = "theme = \"dark\"\nshow_hidden = true\n";
        std::fs::write(&file, old).expect("written");

        let loaded = load(dir.path());

        // 0 → 1 in memory: read as it says, no backup, the file as it was.
        assert!(loaded.writable);
        assert_eq!(loaded.backup, None);
        assert_eq!(loaded.settings.version, SETTINGS_VERSION);
        assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        assert!(first(&loaded.settings).show_hidden);
        assert_eq!(std::fs::read_to_string(&file).expect("kept"), old);
        // The next save writes the version, first, and nothing else is lost.
        loaded.settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(&file).expect("saved");
        assert!(text.starts_with("version = 3\n"), "{text}");
        assert_eq!(load(dir.path()), writable(loaded.settings));
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        // A fresh start writes it too.
        assert!(
            Settings::default()
                .to_text()
                .expect("text")
                .starts_with("version = 3\n")
        );
    }

    #[test]
    fn migrating_adds_the_version_and_changes_nothing_else_of_a_file_with_the_tree_s_mode() {
        let dir = tempfile::tempdir().expect("a temp dir");
        // Settings of this version, which say the tree's mode already: no step changes them
        // but for the version.
        let mut zero: toml::Table =
            toml::from_str(&full(dir.path()).to_text().expect("text")).expect("a table");
        zero.remove("version").expect("written with a version");
        let with_version = |version: i64| {
            let mut doc = zero.clone();
            doc.insert("version".to_owned(), toml::Value::Integer(version));
            doc
        };
        let three = with_version(3);

        assert_eq!(migrate(zero.clone(), 0), Ok(three.clone()));
        assert_eq!(migrate(with_version(1), 1), Ok(three.clone()));
        assert_eq!(migrate(with_version(2), 2), Ok(three.clone()));
        // A file at the current version stays as it is; a newer one is not migrated.
        assert_eq!(migrate(three.clone(), 3), Ok(three.clone()));
        assert_eq!(
            migrate(with_version(4), 4),
            Err(MigrateError::Newer { found: 4 })
        );
        // A version that says nothing readable counts as 0.
        for odd in ["version = \"one\"\n", "version = -3\n", "version = 1.5\n"] {
            let doc: toml::Table = toml::from_str(odd).expect("a table");
            let from = version_of_value(doc.get("version"));
            assert_eq!(from, 0, "{odd}");
            assert_eq!(parse(odd).expect("read").version, 3, "{odd}");
        }
    }

    /// The first window's table of `doc` (`[[windows]]`, version 3).
    fn window_of(doc: &toml::Table) -> &toml::Table {
        doc.get("windows")
            .and_then(toml::Value::as_array)
            .and_then(|windows| windows.first())
            .and_then(toml::Value::as_table)
            .expect("a window's table")
    }

    /// The `[layout]` table of the first window of `doc`.
    fn layout_of(doc: &toml::Table) -> &toml::Table {
        window_of(doc)
            .get("layout")
            .and_then(toml::Value::as_table)
            .expect("a layout table")
    }

    #[test]
    fn migrating_from_one_turns_the_tree_s_flag_into_its_mode() {
        let doc = |text: &str| -> toml::Table { toml::from_str(text).expect("a table") };
        let tree = |doc: &toml::Table| layout_of(doc).get("tree").cloned();
        let mode = |name: &str| Some(toml::Value::String(name.to_owned()));
        for (flag, wanted) in [
            ("hide_tree = true\n", "hidden"),
            ("hide_tree = false\n", "shared"),
            // A value of no flag showed the tree, as the shared one.
            ("hide_tree = 1\n", "shared"),
            ("hide_tree = \"yes\"\n", "shared"),
            ("", "shared"),
        ] {
            let text = format!("version = 1\n\n[layout]\nstacked = true\n{flag}");
            let migrated = migrate(doc(&text), 1).expect("migrated");
            assert_eq!(tree(&migrated), mode(wanted), "{flag}");
            assert!(!layout_of(&migrated).contains_key("hide_tree"), "{flag}");
            // The rest of the table stays.
            assert_eq!(
                layout_of(&migrated).get("stacked"),
                Some(&toml::Value::Boolean(true))
            );
            assert_eq!(migrated.get("version"), Some(&toml::Value::Integer(3)));
        }
        // A version 0 file (the first demos) goes the same way, through 1.
        let migrated = migrate(doc("[layout]\nhide_tree = true\n"), 0).expect("migrated");
        assert_eq!(tree(&migrated), mode("hidden"));
        // A `tree` the table has already (a newer version wrote it, an older one kept it) stays;
        // the flag goes.
        let migrated = migrate(
            doc("version = 1\n[layout]\nhide_tree = true\ntree = \"per-pane\"\n"),
            1,
        )
        .expect("migrated");
        assert_eq!(tree(&migrated), mode("per-pane"));
        assert!(!layout_of(&migrated).contains_key("hide_tree"));
        // A file without a layout table gets none, nor a window.
        let migrated = migrate(doc("version = 1\ntheme = \"dark\"\n"), 1).expect("migrated");
        assert!(!migrated.contains_key("layout") && !migrated.contains_key("windows"));
        // A layout that is no table is left as it is (the read takes its default).
        let migrated = migrate(doc("version = 1\nlayout = 5\n"), 1).expect("migrated");
        assert_eq!(
            window_of(&migrated).get("layout"),
            Some(&toml::Value::Integer(5))
        );
    }

    /// A settings file as 0.4.0 wrote it: version 1, the layout with `hide_tree`, and the keys
    /// of that version (`layout` is the text of the `[layout]` table's keys, or none).
    fn file_of_0_4_0(layout: Option<&str>, a: &str) -> String {
        let mut text = format!(
            "version = 1\ntheme = \"dark\"\nshow_hidden = true\nwindow = [1500, 900]\n\
             active_pane = 1\nrecent_targets = []\ndrag_default = \"copy\"\n\
             move_undo_toast = true\nsystem_menu_first = false\nshow_thumbnails = true\n\
             long_press = true\nlong_press_ms = 500\ncheckbox_select = false\n\
             recent_folders = []\n\n[[panes]]\ntabs = [{a}]\nactive = 0\n\n[[panes]]\n\
             tabs = [{a}]\nactive = 0\n"
        );
        if let Some(layout) = layout {
            text = format!(
                "{text}\n[layout]\nsingle_pane = false\nstacked = false\nsplit = 0.5\n{layout}\
                 preview = false\n"
            );
        }
        text
    }

    /// A settings file as the 0.5.0 builds before this version wrote it: version 1, with the keys
    /// those builds added (`on_error`, `pick_start`, `jobs_window`) and `hide_tree`.
    fn file_of_0_5_0_pre(hide_tree: &str, a: &str) -> String {
        format!(
            "version = 1\ntheme = \"light\"\nshow_hidden = false\nwindow = [1400, 860]\n\
             active_pane = 0\nrecent_targets = [{a}]\ndrag_default = \"move\"\n\
             move_undo_toast = true\nsystem_menu_first = false\nshow_thumbnails = true\n\
             long_press = true\nlong_press_ms = 800\ncheckbox_select = false\n\
             on_error = \"ask\"\npick_start = \"last\"\nrecent_folders = [{a}]\n\n\
             [layout]\nsingle_pane = false\nstacked = true\nsplit = 0.4\n{hide_tree}\
             preview = true\njobs_window = true\n\n[[panes]]\ntabs = [{a}]\nactive = 0\n"
        )
    }

    #[test]
    fn a_0_4_0_file_opens_with_the_tree_it_showed_and_is_written_back_as_version_3() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        for (layout, wanted) in [
            (Some("hide_tree = true\n"), TreeMode::Hidden),
            (Some("hide_tree = false\n"), TreeMode::Shared),
            (Some(""), TreeMode::Shared),
            (None, TreeMode::Shared),
        ] {
            let text = file_of_0_4_0(layout, &a);
            std::fs::write(&file, &text).expect("written");

            let loaded = load_at(dir.path());

            // Read in memory, not backed up, the file as it was.
            assert!(loaded.writable && loaded.backup.is_none(), "{layout:?}");
            assert_eq!(backups(dir.path()), Vec::<String>::new(), "{layout:?}");
            assert_eq!(std::fs::read_to_string(&file).expect("kept"), text);
            let settings = loaded.settings;
            assert_eq!(settings.version, 3, "{layout:?}");
            assert_eq!(settings.windows.len(), 1, "its one window");
            let session = first(&settings).session();
            // The same screen as 0.4.0 showed: the tree as it was, the rest of the layout too.
            assert_eq!(session.layout.tree, wanted, "{layout:?}");
            assert!(session.layout.dual && !session.layout.stacked && !session.layout.preview);
            assert!(session.layout.toolbar && !session.layout.jobs_window);
            assert_eq!(session.active_pane, 1);
            assert!(session.show_hidden);
            assert_eq!(settings.theme, ThemeChoice::Dark);
            assert_eq!(settings.drag_default, DragDefault::Copy);
            assert_eq!(first(&settings).window_size(), Some((1500, 900)));
            // Where it was is not known: the system places it.
            assert_eq!(first(&settings).saved_place().position, None);
            assert!(!first(&settings).saved_place().maximized);
            assert!(
                first(&settings).layout.extra.is_empty(),
                "no flag left behind"
            );
            // The next save writes version 3, with the mode in place of the flag.
            settings.save(dir.path()).expect("saved");
            let written = std::fs::read_to_string(&file).expect("saved");
            assert!(written.starts_with("version = 3\n"), "{written}");
            assert!(!written.contains("hide_tree"), "{written}");
            let name = match wanted {
                TreeMode::Hidden => "hidden",
                TreeMode::Shared | TreeMode::PerPane => "shared",
            };
            assert!(written.contains(&format!("tree = \"{name}\"")), "{written}");
            assert_eq!(load(dir.path()), writable(settings), "{layout:?}");
        }
    }

    #[test]
    fn a_0_4_0_file_keeps_the_view_it_named_for_each_folder() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        // Each view name 0.4.0 wrote, and an entry without one (자세히).
        let named = [
            (Some("details"), ViewMode::Details),
            (Some("list"), ViewMode::List),
            (Some("small-icons"), ViewMode::SmallIcons),
            (Some("medium-icons"), ViewMode::MediumIcons),
            (Some("large-icons"), ViewMode::LargeIcons),
            (Some("extra-large-icons"), ViewMode::ExtraLargeIcons),
            (None, ViewMode::Details),
        ];
        let mut text = file_of_0_4_0(Some(""), &a);
        for (i, (name, _)) in named.iter().enumerate() {
            let at = toml_string(&folder(dir.path(), &format!("v{i}")).to_uri());
            let mode = name
                .map(|name| format!("mode = \"{name}\"\n"))
                .unwrap_or_default();
            text += "\n[[folder_views]]\nfolder = ";
            text += &at;
            text += "\n";
            text += &mode;
            text += "sort = \"modified\"\n";
        }
        std::fs::write(&file, &text).expect("written");

        let loaded = load_at(dir.path());
        assert!(loaded.writable && loaded.backup.is_none());
        let views = loaded.settings.views();
        for (i, (name, wanted)) in named.iter().enumerate() {
            let own = views
                .own(&folder(dir.path(), &format!("v{i}")))
                .expect("its view");
            assert_eq!(own.view.mode, *wanted, "{name:?}");
            assert_eq!(own.unknown, UnknownParts::default(), "{name:?}");
            assert_eq!(own.view.sort.primary.key, rf_vfs::SortKey::Modified);
        }
        // Saved and read again: the same views, the same names for them.
        loaded.settings.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        for (name, _) in &named {
            if let Some(name) = name.filter(|name| *name != "details") {
                assert!(written.contains(&format!("mode = \"{name}\"")), "{written}");
            }
        }
        assert!(!written.contains("thumb_size"), "{written}");
        assert_eq!(load(dir.path()).settings.views(), views);
    }

    #[test]
    fn the_thumbnail_view_keeps_its_size_for_its_folder() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let (big, plain, tiles) = (
            folder(dir.path(), "big"),
            folder(dir.path(), "plain"),
            folder(dir.path(), "tiles"),
        );
        let mut store = ViewStore::default();
        let view = |mode| FolderView {
            mode,
            ..FolderView::default()
        };
        store.remember(&big, view(ViewMode::thumbnails(300)));
        store.remember(&plain, view(ViewMode::thumbnails(DEFAULT_THUMB_SIZE)));
        store.remember(&tiles, view(ViewMode::Tiles));
        let mut settings = Settings::default();
        settings.set_views(&store);
        let text = settings.to_text().expect("text");
        // The size is written apart from the mode's name, and only when it is not the default.
        assert_eq!(text.matches("mode = \"thumbnails\"").count(), 2, "{text}");
        assert_eq!(text.matches("thumb_size = 300").count(), 1, "{text}");
        assert_eq!(text.matches("thumb_size").count(), 1, "{text}");
        assert!(text.contains("mode = \"tiles\""), "{text}");
        std::fs::write(dir.path().join(FILE_NAME), &text).expect("written");
        let views = load(dir.path()).settings.views();
        let mode = |at: &VPath| views.own(at).map(|own| own.view.mode);
        assert_eq!(mode(&big), Some(ViewMode::thumbnails(300)));
        assert_eq!(mode(&plain), Some(ViewMode::thumbnails(DEFAULT_THUMB_SIZE)));
        assert_eq!(mode(&tiles), Some(ViewMode::Tiles));

        // A size past the slider's ends is brought to them; one that is no size, or a size of
        // another mode, is none.
        let entry = |extra: &str| -> ViewMode {
            let text = format!("[[folder_views]]\nfolder = \"x\"\n{extra}");
            let settings: Settings = toml::from_str(&text).expect("read");
            settings.folder_views[0].stored().view.mode
        };
        assert_eq!(
            entry("mode = \"thumbnails\"\nthumb_size = 9000\n"),
            ViewMode::thumbnails(MAX_THUMB_SIZE)
        );
        assert_eq!(
            entry("mode = \"thumbnails\"\nthumb_size = 10\n"),
            ViewMode::thumbnails(MIN_THUMB_SIZE)
        );
        for odd in ["-5", "\"big\"", "2.5", "0"] {
            assert_eq!(
                entry(&format!("mode = \"thumbnails\"\nthumb_size = {odd}\n")),
                ViewMode::thumbnails(DEFAULT_THUMB_SIZE),
                "{odd}"
            );
        }
        assert_eq!(entry("mode = \"list\"\nthumb_size = 300\n"), ViewMode::List);
    }

    #[test]
    fn a_thumbnail_size_beside_another_mode_is_written_back_as_it_is() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let at = folder(dir.path(), "x");
        let uri = toml_string(&at.to_uri());
        let read = |text: &str| -> FolderViewSettings {
            let settings: Settings =
                toml::from_str(&format!("[[folder_views]]\nfolder = {uri}\n{text}")).expect("read");
            settings.folder_views[0].clone()
        };
        // Beside a mode this version knows, and one it does not: shown as that mode (자세히 for
        // the unknown one), the size kept as written.
        for (text, shown) in [
            ("mode = \"list\"\nthumb_size = 300\n", ViewMode::List),
            ("thumb_size = 9000\n", ViewMode::Details),
            ("mode = \"gallery\"\nthumb_size = 300\n", ViewMode::Details),
        ] {
            let stored = read(text).stored();
            assert_eq!(stored.view.mode, shown, "{text}");
            assert_eq!(FolderViewSettings::of(&stored), read(text), "{text}");
        }
        // The thumbnails chosen here: their own size from then on, the written one gone, also
        // after another mode is chosen.
        let mut store = ViewStore::new(
            vec![read("mode = \"list\"\nthumb_size = 300\n").stored()],
            Os::CURRENT,
        );
        let own = |store: &ViewStore| store.own(&at).expect("its view").clone();
        assert_eq!(own(&store).unknown.thumb_size, Some(300));
        let mut view = own(&store).view;
        view.mode = ViewMode::thumbnails(250);
        store.remember(&at, view.clone());
        assert_eq!(own(&store).unknown.thumb_size, None);
        assert_eq!(FolderViewSettings::of(&own(&store)).thumb_size, 250);
        view.mode = ViewMode::Details;
        store.remember(&at, view);
        assert_eq!(FolderViewSettings::of(&own(&store)).thumb_size, 0);
    }

    #[test]
    fn a_0_5_0_pre_file_opens_with_the_tree_it_showed() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        for (hide_tree, wanted) in [
            ("hide_tree = true\n", TreeMode::Hidden),
            ("hide_tree = false\n", TreeMode::Shared),
            ("", TreeMode::Shared),
        ] {
            std::fs::write(&file, file_of_0_5_0_pre(hide_tree, &a)).expect("written");

            let loaded = load_at(dir.path());

            assert!(loaded.writable && loaded.backup.is_none(), "{hide_tree:?}");
            assert_eq!(backups(dir.path()), Vec::<String>::new());
            let settings = loaded.settings;
            assert_eq!(settings.version, 3);
            let layout = first(&settings).session().layout;
            assert_eq!(layout.tree, wanted, "{hide_tree:?}");
            // The keys of those builds stay as they were.
            assert!(layout.stacked && layout.preview && layout.jobs_window && layout.toolbar);
            assert!((layout.share() - 0.4).abs() < 1e-6);
            assert_eq!(settings.on_error, OnError::Ask);
            assert_eq!(settings.pick_start, PickStart::Last);
            assert_eq!(settings.long_press_ms, 800);
            assert_eq!(settings.theme, ThemeChoice::Light);
            assert_eq!(settings.recent_visits(), [folder(dir.path(), "a")]);
            assert!(first(&settings).layout.extra.is_empty());
        }
    }

    #[test]
    fn a_version_2_file_round_trips_with_each_tree_mode_the_toolbar_and_the_window_s_place() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let text = "version = 2\ntheme = \"dark\"\nwindow = [1400, 900]\n\
                    window_at = [-1600, 120]\nmaximized = true\n\n[layout]\n\
                    tree = \"per-pane\"\nhide_toolbar = true\nstacked = true\n";
        std::fs::write(&file, text).expect("written");

        let loaded = load_at(dir.path());

        assert!(loaded.writable && loaded.backup.is_none());
        let settings = loaded.settings;
        assert_eq!(settings.version, 3);
        let layout = first(&settings).session().layout;
        assert_eq!(layout.tree, TreeMode::PerPane);
        assert!(!layout.toolbar && layout.stacked);
        assert_eq!(
            first(&settings).saved_place(),
            SavedPlace {
                position: Some((-1600, 120)),
                size: Some((1400, 900)),
                maximized: true,
            }
        );
        // Written back and read again, the same; each mode by its own name.
        settings.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        for part in [
            "version = 3\n",
            "[[windows]]",
            "tree = \"per-pane\"",
            "hide_toolbar = true",
            "window_at = [-1600, 120]",
            "maximized = true",
        ] {
            assert!(written.contains(part), "{part} in {written}");
        }
        assert_eq!(load(dir.path()), writable(settings.clone()));
        for (mode, name) in [
            (TreeMode::Shared, "shared"),
            (TreeMode::PerPane, "per-pane"),
            (TreeMode::Hidden, "hidden"),
        ] {
            let mut session = first(&settings).session();
            session.layout.tree = mode;
            let mut changed = settings.clone();
            first_mut(&mut changed).set_session(&session);
            changed.save(dir.path()).expect("saved");
            let written = std::fs::read_to_string(&file).expect("saved");
            assert!(written.contains(&format!("tree = \"{name}\"")), "{written}");
            assert_eq!(
                first(&load(dir.path()).settings).session().layout.tree,
                mode
            );
        }
        // Shown, the toolbar is not written; nor is a window that is not maximized.
        let mut session = first(&settings).session();
        session.layout.toolbar = true;
        let mut shown = settings;
        first_mut(&mut shown).set_session(&session);
        first_mut(&mut shown).maximized = false;
        let text = shown.to_text().expect("text");
        assert!(
            !text.contains("hide_toolbar") && !text.contains("maximized"),
            "{text}"
        );
    }

    #[test]
    fn a_tree_mode_this_version_does_not_know_is_the_shared_tree_and_no_reason_for_a_backup() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        for odd in ["\"floating\"", "5", "true", "[\"per-pane\"]"] {
            let text = format!(
                "version = 2\ntheme = \"dark\"\n\n[layout]\ntree = {odd}\nstacked = true\n"
            );
            std::fs::write(&file, &text).expect("written");

            let loaded = load_at(dir.path());

            assert!(loaded.writable, "{odd}");
            assert_eq!(loaded.backup, None, "{odd}");
            assert_eq!(backups(dir.path()), Vec::<String>::new(), "{odd}");
            assert_eq!(std::fs::read_to_string(&file).expect("kept"), text);
            let layout = first(&loaded.settings).session().layout;
            assert_eq!(layout.tree, TreeMode::Shared, "{odd}");
            // One odd value costs no other key.
            assert!(layout.stacked, "{odd}");
            assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        }
    }

    #[test]
    fn a_file_of_version_4_is_read_as_far_as_it_goes_and_not_migrated() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let text = "version = 4\ntheme = \"dark\"\nhalo = 4\nwindow = [900, 700]\n\n\
                    [[windows]]\nwindow_at = [10, 20]\nmaximized = \"maybe\"\nglow = 2\n\n\
                    [windows.layout]\ntree = \"per-pane\"\nhide_tree = true\n\
                    hide_toolbar = true\ntabs_below = true\n";
        std::fs::write(&file, text).expect("written");

        let loaded = load_at(dir.path());

        // Not backed up, not moved, not migrated: what this version knows, and the rest kept.
        assert!(loaded.writable && loaded.backup.is_none());
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        let settings = loaded.settings;
        assert_eq!(settings.version, 4);
        assert_eq!(settings.windows.len(), 1);
        let layout = first(&settings).session().layout;
        assert_eq!(layout.tree, TreeMode::PerPane);
        assert!(!layout.toolbar);
        assert_eq!(first(&settings).window_at, Some((10, 20)));
        assert!(!first(&settings).maximized, "a value it cannot read");
        assert_eq!(settings.theme, ThemeChoice::Dark);
        // A version 4's `hide_tree` is none of this version's: it stays as it was, with the keys
        // this version does not know (a window's key at the top among them: no migration
        // moves it), and the version too.
        assert_eq!(
            first(&settings).layout.extra.get("hide_tree"),
            Some(&toml::Value::Boolean(true))
        );
        assert_eq!(first(&settings).window, None);
        let written = settings.to_text().expect("text");
        for part in [
            "version = 4\n",
            "halo = 4",
            "window = [900, 700]",
            "glow = 2",
            "tabs_below = true",
            "hide_tree = true",
            "tree = \"per-pane\"",
        ] {
            assert!(written.contains(part), "{part} in {written}");
        }
        // A version 4 file with a mode this version does not know shows the shared tree.
        std::fs::write(
            &file,
            "version = 4\n[[windows]]\n[windows.layout]\ntree = \"floating\"\n",
        )
        .expect("written");
        let loaded = load_at(dir.path());
        assert!(loaded.backup.is_none());
        assert_eq!(
            first(&loaded.settings).session().layout.tree,
            TreeMode::Shared
        );
    }

    #[test]
    fn the_window_s_place_reads_back_and_odd_values_cost_nothing_else() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // None of it until the first save.
        let defaults = Settings::default();
        assert_eq!(first(&defaults).saved_place(), SavedPlace::default());
        let text = defaults.to_text().expect("text");
        assert!(
            !text.contains("window_at") && !text.contains("maximized"),
            "{text}"
        );
        // Values this version cannot read: none of them, and the rest stays.
        for odd in [
            "window_at = \"left\"\n",
            "window_at = [1]\n",
            "window_at = [1.5, 2]\n",
            "window_at = [5000000000, 0]\n",
        ] {
            std::fs::write(&file, format!("{odd}theme = \"dark\"\nmaximized = true\n"))
                .expect("written");
            let loaded = load(dir.path());
            assert!(loaded.backup.is_none(), "{odd}");
            assert_eq!(first(&loaded.settings).window_at, None, "{odd}");
            assert!(first(&loaded.settings).maximized, "{odd}");
            assert_eq!(loaded.settings.theme, ThemeChoice::Dark);
        }
    }

    #[test]
    fn a_file_that_cannot_be_used_is_moved_to_a_backup_and_the_app_starts_with_the_defaults() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);

        for (n, broken) in [
            &b"theme = \"dark\"\npanes = [[[[\n"[..],
            b"theme = \"dark\"\ntheme = \"light\"\n",
            b"\xFF\xFE not text",
        ]
        .into_iter()
        .enumerate()
        {
            std::fs::write(&file, broken).expect("written");
            let loaded = load_at(dir.path());
            let name = if n == 0 {
                STAMPED.to_owned()
            } else {
                format!("{STAMPED}-{}", n + 1)
            };
            let backup = dir.path().join(&name);
            assert_eq!(
                loaded,
                Loaded {
                    settings: Settings::default(),
                    writable: true,
                    backup: Some(backup.clone()),
                }
            );
            // Moved, not copied: the file is gone, the backup holds its bytes.
            assert!(!file.exists(), "{broken:?} stays in place");
            assert_eq!(std::fs::read(&backup).expect("backed up"), broken);
            // The notice, once the window is open, names the backup.
            assert_eq!(
                crate::words::settings_backed_up(&backup),
                format!(
                    "설정 파일을 읽을 수 없어 백업하고 기본값으로 시작했습니다: {}",
                    backup.display()
                )
            );
        }
        // Every file that was moved is still there.
        assert_eq!(
            backups(dir.path()),
            [STAMPED, &format!("{STAMPED}-2"), &format!("{STAMPED}-3")]
        );

        // Settings saved after that load as usual, and nothing is backed up again.
        full(dir.path()).save(dir.path()).expect("saved");
        assert_eq!(load_at(dir.path()), writable(full(dir.path())));
        assert_eq!(backups(dir.path()).len(), 3);
    }

    #[test]
    fn a_backup_never_takes_the_place_of_a_file_that_is_there() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // The name of this second, and the next two, are taken.
        for taken in [STAMPED.to_owned(), format!("{STAMPED}-2")] {
            std::fs::write(dir.path().join(taken), "an older backup").expect("written");
        }
        std::fs::write(&file, "theme = [[[").expect("written");

        let loaded = load_at(dir.path());

        assert_eq!(loaded.backup, Some(dir.path().join(format!("{STAMPED}-3"))));
        assert!(loaded.writable);
        for taken in [STAMPED.to_owned(), format!("{STAMPED}-2")] {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(taken)).expect("kept"),
                "an older backup"
            );
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join(format!("{STAMPED}-3"))).expect("moved"),
            "theme = [[["
        );
        assert_eq!(FILE.backup_name(at()), STAMPED);
    }

    #[test]
    fn a_file_with_every_backup_name_taken_stays_and_is_not_written_over() {
        let dir = tempfile::tempdir().expect("a temp dir");
        for taken in [STAMPED.to_owned(), format!("{STAMPED}-2")] {
            std::fs::write(dir.path().join(taken), "older").expect("written");
        }
    }

    #[test]
    fn a_file_of_a_newer_version_that_can_be_read_is_kept_as_it_is() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let newer = "version = 7\ntheme = \"neon\"\nzoom = 3\n\n[[windows]]\n\
                     show_hidden = true\nglow = 2\n\n[sparkle]\nlevel = 9\n";
        std::fs::write(&file, newer).expect("written");

        let loaded = load_at(dir.path());

        // Read as far as it goes, not backed up, not moved.
        assert!(loaded.writable);
        assert_eq!(loaded.backup, None);
        assert!(file.is_file());
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        let settings = loaded.settings;
        assert_eq!(settings.version, 7);
        assert_eq!(
            settings.theme,
            ThemeChoice::Glow,
            "a theme it does not know"
        );
        assert!(first(&settings).show_hidden);
        // Its keys and its version are written back.
        let text = settings.to_text().expect("text");
        assert!(text.starts_with("version = 7\n"), "{text}");
        assert!(text.contains("zoom = 3"), "{text}");
        assert!(text.contains("glow = 2"), "{text}");
        assert!(text.contains("[sparkle]"), "{text}");
        assert_eq!(peek_look(dir.path()).theme, ThemeChoice::Glow);
    }

    #[test]
    fn a_file_of_a_newer_version_that_cannot_be_read_is_backed_up() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let newer = "version = 7\nwhen = tomorrow at noon\n";
        std::fs::write(&file, newer).expect("written");

        let loaded = load_at(dir.path());

        let backup = dir.path().join(STAMPED);
        assert_eq!(
            loaded,
            Loaded {
                settings: Settings::default(),
                writable: true,
                backup: Some(backup.clone()),
            }
        );
        assert!(!file.exists());
        assert_eq!(std::fs::read_to_string(backup).expect("moved"), newer);
    }

    #[test]
    fn a_huge_file_is_moved_to_a_backup() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let huge = format!("# {}\n", "x".repeat(usize::try_from(FILE.limit).unwrap()));
        std::fs::write(dir.path().join(FILE_NAME), huge).expect("written");
        assert_eq!(load(dir.path()).settings, Settings::default());
        assert_eq!(backups(dir.path()).len(), 1);
        assert!(!dir.path().join(FILE_NAME).exists());
    }

    #[test]
    fn a_file_that_cannot_be_read_or_backed_up_is_never_replaced() {
        // A folder in the place of the file: it cannot be read, and stays.
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        std::fs::create_dir(&file).expect("made");
        std::fs::write(file.join("keep"), "keep").expect("written");
        let loaded = load(dir.path());
        assert_eq!(loaded.settings, Settings::default());
        assert!(!loaded.writable);
        assert_eq!(loaded.backup, None);
        assert!(file.join("keep").is_file());
        assert_eq!(backups(dir.path()), Vec::<String>::new());

        // A broken file that cannot be moved: it stays, nothing is told, and the run that
        // starts with the defaults never saves over it.
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        std::fs::write(&file, "theme = [[[").expect("written");
        let loaded = load_with(dir.path(), &at, &|_, _| {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        });
        assert_eq!(loaded.settings, Settings::default());
        assert!(!loaded.writable);
        assert_eq!(loaded.backup, None);
        let saver = Saver::new(dir.path().to_owned(), loaded.writable);
        let text = full(dir.path()).to_text().expect("text");
        assert!(matches!(
            saver.save_within(text, Duration::from_secs(10)),
            Some(Ok(()))
        ));
        assert_eq!(
            std::fs::read_to_string(&file).expect("still there"),
            "theme = [[["
        );
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        assert!(!FILE.temp_path(dir.path()).exists());
    }

    #[test]
    fn a_nan_of_a_newer_version_reads_the_same_each_time() {
        let dir = tempfile::tempdir().expect("a temp dir");
        std::fs::write(dir.path().join(FILE_NAME), "theme = \"dark\"\nzoom = nan\n")
            .expect("written");
        let settings = load(dir.path()).settings;
        assert_ne!(settings, settings.clone(), "a nan is not equal to itself");
        let text = settings.to_text().expect("text");
        assert_eq!(settings.clone().to_text().expect("text"), text);
        assert!(text.contains("zoom = nan"));
    }

    #[test]
    fn missing_folders_fall_back_to_home() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let home = folder(dir.path(), "home");
        let a = folder(dir.path(), "a");
        let b = folder(dir.path(), "b");
        let gone = folder(dir.path(), "gone");
        let slow = folder(dir.path(), "slow");
        let unplugged = folder(dir.path(), "usb");
        for made in [&home, &a, &b, &slow] {
            std::fs::create_dir(made.as_local().expect("local")).expect("made");
        }
        let mut stored = Settings::default();
        first_mut(&mut stored).set_session(&Session {
            panes: [
                SessionPane {
                    tabs: vec![a.clone(), gone.clone(), b.clone()],
                    active: 1,
                    pinned: Vec::new(),
                },
                SessionPane {
                    tabs: vec![slow.clone(), gone.clone(), unplugged.clone()],
                    active: 0,
                    pinned: Vec::new(),
                },
            ],
            active_pane: 1,
            show_hidden: false,
            hide_extensions: false,
            layout: Layout::default(),
        });
        stored.save(dir.path()).expect("saved");
        let session = first(&load(dir.path()).settings).session();
        assert_eq!(
            session.folders(),
            [a.clone(), gone, b.clone(), slow.clone(), unplugged.clone()]
        );

        // The slow folder is not looked at in time; the unplugged one's drive is not there.
        let (restored, waiting) = session.resolve(&home, |path| {
            if *path == slow {
                None
            } else if *path == unplugged {
                Some(Found::Offline)
            } else if path.as_local().is_some_and(Path::is_dir) {
                Some(Found::Folder)
            } else {
                Some(Found::Gone)
            }
        });

        assert_eq!(restored.panes[0].tabs, [a, home.clone(), b]);
        assert_eq!(restored.panes[0].active, 1);
        assert_eq!(restored.panes[1].tabs, [home.clone(), home.clone(), home]);
        assert_eq!(restored.active_pane, 1);
        assert_eq!(
            waiting,
            [
                Waiting {
                    side: 1,
                    tab: 0,
                    path: slow
                },
                Waiting {
                    side: 1,
                    tab: 2,
                    path: unplugged
                }
            ]
        );
    }

    #[test]
    fn the_window_size_is_kept_in_bounds() {
        let sized = |window| {
            one_window(WindowSession {
                window: Some(window),
                ..WindowSession::default()
            })
        };
        assert_eq!(first(&sized((1500, 900))).window_size(), Some((1500, 900)));
        assert_eq!(first(&sized((300, 200))).window_size(), Some(MIN_WINDOW));
        assert_eq!(first(&sized((1000, 100))).window_size(), Some((1000, 560)));
        assert_eq!(
            first(&sized((u32::MAX, u32::MAX))).window_size(),
            Some(MAX_WINDOW)
        );
    }

    /// A settings file as 0.5.0 (tag v0.5.0, 31b01af) writes it, every key of it in its order:
    /// version 2; the look; the main window's place, maximized, with extensions hidden; a
    /// favorite (`b`); the job panel in a window of its own (`jobs_window`), with no place for
    /// that window; the two panes over `a` and `b`; and the view of `a`.
    fn file_of_0_5_0(a: &str, b: &str) -> String {
        format!(
            "version = 2\ntheme = \"dark\"\ndensity = \"roomy\"\nfont_scale = 115\n\
             language = \"en\"\nshow_hidden = false\nhide_extensions = true\n\
             window = [1400, 860]\nwindow_at = [120, 80]\nmaximized = true\nactive_pane = 0\n\
             recent_targets = []\ndrag_default = \"move\"\nmove_undo_toast = true\n\
             system_menu_first = false\nshow_thumbnails = true\nlong_press = true\n\
             long_press_ms = 500\ncheckbox_select = false\non_error = \"continue\"\n\
             pick_start = \"opposite\"\nrecent_folders = []\nrecent_folded = true\n\n\
             [[favorites]]\nname = \"b\"\npath = {b}\n\n\
             [layout]\nsingle_pane = false\nstacked = false\nsplit = 0.5\ntree = \"shared\"\n\
             preview = false\njobs_window = true\n\n\
             [[panes]]\ntabs = [{a}]\nactive = 0\n\n[[panes]]\ntabs = [{b}]\nactive = 0\n\n\
             [[folder_views]]\nfolder = {a}\nmode = \"list\"\nsort = \"size\"\n\
             descending = true\n"
        )
    }

    #[test]
    fn a_0_5_0_file_opens_the_job_window_where_the_system_puts_it() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        let b = toml_string(&folder(dir.path(), "b").to_uri());
        let text = file_of_0_5_0(&a, &b);
        std::fs::write(&file, &text).expect("written");

        let loaded = load_at(dir.path());

        // Read in memory, not backed up, as version 3 (`a_0_5_0_settings_file_opens_as_its_one_
        // window`); the job window's key is one added beside the others.
        assert!(loaded.writable && loaded.backup.is_none());
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        let settings = loaded.settings;
        assert_eq!(settings.version, SETTINGS_VERSION);
        assert_eq!(SETTINGS_VERSION, 3);
        assert!(first(&settings).session().layout.jobs_window);
        assert_eq!(settings.job_window, None);
        assert_eq!(settings.job_window_place(), SavedPlace::default());
        assert!(settings.extra.is_empty(), "{:?}", settings.extra);
        // The main window's place is as it was.
        assert_eq!(first(&settings).saved_place().position, Some((120, 80)));
        // Written back without the key while there is no place to keep.
        settings.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        assert!(written.starts_with("version = 3\n"), "{written}");
        assert!(!written.contains("job_window"), "{written}");
        assert_eq!(load(dir.path()), writable(settings));
    }

    /// LAY-07: 0.5.0's file (version 2) kept the place, tabs, active pane, hidden items,
    /// extensions and layout of its one window at the top. This version reads it as the list of
    /// that one window, the active one, and every other key as it was.
    #[test]
    fn a_0_5_0_settings_file_opens_as_its_one_window() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let a = toml_string(&folder(dir.path(), "a").to_uri());
        let b = toml_string(&folder(dir.path(), "b").to_uri());
        let text = file_of_0_5_0(&a, &b);
        std::fs::write(&file, &text).expect("written");

        let loaded = load_at(dir.path());

        // Read in memory, not backed up, the file as it was.
        assert!(loaded.writable && loaded.backup.is_none());
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        assert_eq!(std::fs::read_to_string(&file).expect("kept"), text);
        let settings = loaded.settings;
        assert_eq!(settings.version, 3);
        let (windows, active) = settings.window_list();
        assert_eq!((windows.len(), active), (1, 0));
        let window = &windows[0];
        assert_eq!(window.window_size(), Some((1400, 860)));
        assert_eq!(window.saved_place().position, Some((120, 80)));
        assert!(window.maximized && !window.show_hidden && window.hide_extensions);
        let session = window.session();
        assert_eq!(session.panes[0].tabs, [folder(dir.path(), "a")]);
        assert_eq!(session.panes[1].tabs, [folder(dir.path(), "b")]);
        assert_eq!(session.active_pane, 0);
        assert!(session.layout.dual && session.layout.jobs_window && !session.layout.preview);
        assert!(window.extra.is_empty() && window.layout.extra.is_empty());
        assert!(settings.extra.is_empty(), "{:?}", settings.extra);
        assert_eq!(settings.theme, ThemeChoice::Dark);
        assert_eq!(settings.drag_default, DragDefault::Move);
        // What every window shares stays at the top: the look, the favorites, the folders' views.
        assert_eq!(
            (settings.density, settings.font_scale, settings.language),
            (Density::Roomy, FontScale::Larger, LanguageChoice::En)
        );
        assert_eq!(
            settings.favorites,
            [Favorite::new("b", &folder(dir.path(), "b"))]
        );
        assert!(settings.recent_folded);
        assert_eq!(settings.folder_views.len(), 1);
        assert_eq!(
            settings.folder_views[0].folder,
            folder(dir.path(), "a").to_uri()
        );
        assert_eq!(settings.folder_views[0].mode, "list");
        // The step moves the window's keys, all of them, and changes nothing else.
        let mut wanted: toml::Table = toml::from_str(&text).expect("a table");
        let migrated = migrate(wanted.clone(), 2).expect("migrated");
        let mut own = toml::Table::new();
        for key in WINDOW_KEYS {
            if let Some(value) = wanted.remove(key) {
                own.insert(key.to_owned(), value);
            }
        }
        assert_eq!(own.len(), WINDOW_KEYS.len(), "{own:?}");
        wanted.insert("version".to_owned(), toml::Value::Integer(3));
        wanted.insert(
            "windows".to_owned(),
            toml::Value::Array(vec![toml::Value::Table(own)]),
        );
        assert_eq!(migrated, wanted);
        // Written back as version 3, with the window in the list and none of its keys at the
        // top, and read again the same.
        settings.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        assert!(written.starts_with("version = 3\n"), "{written}");
        assert_eq!(written.matches("[[windows]]").count(), 1, "{written}");
        assert!(
            !written.contains("active_window"),
            "the first is not written: {written}"
        );
        let top: toml::Table = toml::from_str(&written).expect("a table");
        for key in WINDOW_KEYS {
            assert!(!top.contains_key(key), "{key} in {written}");
        }
        assert_eq!(load(dir.path()), writable(settings));
    }

    /// LAY-07: every window open at the app's end is kept in the order they opened, each with
    /// its own place, tabs, active pane, hidden items, extensions, layout and the keys of a
    /// newer version, with the one active last marked; they read back the same.
    #[test]
    fn the_windows_round_trip_in_their_order_with_the_one_active_last() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        let mut settings = full(dir.path());
        let mut second = WindowSession {
            window: Some((900, 700)),
            window_at: Some((300, 200)),
            ..WindowSession::default()
        };
        let mut layout = Layout::default();
        layout.stacked = true;
        second.set_session(&Session {
            panes: [
                SessionPane {
                    tabs: vec![folder(dir.path(), "b")],
                    active: 0,
                    pinned: Vec::new(),
                },
                SessionPane::default(),
            ],
            active_pane: 0,
            show_hidden: false,
            hide_extensions: false,
            layout,
        });
        second
            .extra
            .insert("glow".to_owned(), toml::Value::Integer(2));
        settings.windows.push(second.clone());
        settings.active_window = 1;

        settings.save(dir.path()).expect("saved");

        let written = std::fs::read_to_string(&file).expect("saved");
        assert!(written.starts_with("version = 3\n"), "{written}");
        assert!(written.contains("active_window = 1\n"), "{written}");
        assert_eq!(written.matches("[[windows]]").count(), 2, "{written}");
        let loaded = load_at(dir.path());
        assert_eq!(loaded, writable(settings.clone()));
        let (windows, active) = loaded.settings.window_list();
        assert_eq!(active, 1);
        assert_eq!(windows[1], second);
        assert_eq!(windows[0], settings.windows[0]);
        assert_eq!(windows[0].window_at, Some((-1200, 40)));
        assert_eq!(
            windows[1].session().panes[0].tabs,
            [folder(dir.path(), "b")]
        );
        assert!(windows[1].session().layout.dual && !windows[0].session().layout.dual);
    }

    /// LAY-07: settings without a window (a first run, a list this version cannot read) open
    /// one at the defaults, and a mark past the list is the last window; an empty list is not
    /// written.
    #[test]
    fn settings_without_a_window_open_one_at_the_defaults() {
        let one = (vec![WindowSession::default()], 0);
        assert_eq!(Settings::default().window_list(), one);
        let text = Settings::default().to_text().expect("text");
        assert!(
            !text.contains("windows") && !text.contains("active_window"),
            "{text}"
        );
        for text in [
            "version = 3\n",
            "version = 3\nwindows = []\n",
            "version = 3\nwindows = 5\nactive_window = 4\n",
            "version = 3\nwindows = [1, \"two\"]\nactive_window = \"first\"\n",
        ] {
            assert_eq!(parse(text).expect("read").window_list(), one, "{text}");
        }
        let settings = parse(
            "version = 3\nactive_window = 7\n\n[[windows]]\nactive_pane = 1\n\n\
             [[windows]]\nshow_hidden = true\nwindow_at = \"left\"\n",
        )
        .expect("read");
        let (windows, active) = settings.window_list();
        assert_eq!(active, 1);
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].active_pane, 1);
        // One value it cannot read costs no other key of its window.
        assert!(windows[1].show_hidden && windows[1].window_at.is_none());
    }

    #[test]
    fn the_job_window_s_place_and_size_round_trip() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        // On a screen left of the main one, as the window system tells its outer corner.
        let settings = Settings {
            job_window: Some(WindowPlace::new(Some((-1500, 220)), (640, 480))),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        assert!(written.starts_with("version = 3\n"), "{written}");
        for part in ["x = -1500", "y = 220", "width = 640", "height = 480"] {
            assert!(written.contains(part), "{part} in {written}");
        }
        let loaded = load(dir.path());
        assert_eq!(loaded, writable(settings.clone()));
        assert_eq!(
            loaded.settings.job_window_place(),
            SavedPlace {
                position: Some((-1500, 220)),
                size: Some((640, 480)),
                maximized: false,
            }
        );
        // Where the window system tells no corner (Wayland): the size alone.
        let unplaced = Settings {
            job_window: Some(WindowPlace::new(None, (700, 600))),
            ..Settings::default()
        };
        unplaced.save(dir.path()).expect("saved");
        let written = std::fs::read_to_string(&file).expect("saved");
        assert!(!written.contains("x ="), "{written}");
        assert_eq!(
            load(dir.path()).settings.job_window_place(),
            SavedPlace {
                position: None,
                size: Some((700, 600)),
                maximized: false,
            }
        );
        // An inline table, as a hand may write it, reads the same.
        std::fs::write(
            &file,
            "version = 2\njob_window = { x = 10, y = 20, width = 600, height = 500 }\n",
        )
        .expect("written");
        let place = load(dir.path()).settings.job_window_place();
        assert_eq!(place.position, Some((10, 20)));
        assert_eq!(place.size, Some((600, 500)));
    }

    #[test]
    fn a_job_window_place_this_version_cannot_read_is_none() {
        let read = |text: &str| {
            let dir = tempfile::tempdir().expect("a temp dir");
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            let loaded = load_at(dir.path());
            assert!(loaded.backup.is_none(), "{text}");
            loaded.settings.job_window_place()
        };
        let place = |position, size| SavedPlace {
            position,
            size,
            maximized: false,
        };
        // No table: no place.
        assert_eq!(read("version = 2\njob_window = 5\n"), SavedPlace::default());
        // A size below the window's least, or past what a window can be, kept in bounds.
        assert_eq!(
            read("version = 2\n[job_window]\nx = 1\ny = 2\nwidth = 100\nheight = 50\n"),
            place(Some((1, 2)), Some(MIN_JOB_WINDOW))
        );
        assert_eq!(
            read("version = 2\n[job_window]\nwidth = 99999999\nheight = 700\n"),
            place(None, Some((MAX_WINDOW.0, 700)))
        );
        // A corner needs both of its keys; a key that is no number is none.
        assert_eq!(
            read("version = 2\n[job_window]\nx = 5\nwidth = 600\nheight = 500\n"),
            place(None, Some((600, 500)))
        );
        assert_eq!(
            read("version = 2\n[job_window]\nx = \"left\"\ny = 3\nwidth = 600\nheight = 500\n"),
            place(None, Some((600, 500)))
        );
        // Without a size, a corner is no place: the window opens at its own size.
        assert_eq!(
            read("version = 2\n[job_window]\nx = 5\ny = 6\nwidth = \"wide\"\nheight = 500\n"),
            SavedPlace::default()
        );
    }

    /// 고대비 is saved as `"high-contrast"` and read back; a build before it (0.4.0 had only
    /// the first three, read with the same `or_default`) reads that as `"system"`.
    #[test]
    fn the_high_contrast_theme_round_trips_and_an_older_build_reads_it_as_system() {
        #[derive(Debug, Default, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum Before {
            #[default]
            System,
            Light,
            Dark,
        }
        #[derive(Deserialize)]
        struct Older {
            #[serde(deserialize_with = "or_default")]
            theme: Before,
        }

        let dir = tempfile::tempdir().expect("a temp dir");
        let settings = Settings {
            theme: ThemeChoice::HighContrast,
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).expect("read");
        assert!(text.contains("theme = \"high-contrast\"\n"), "{text}");
        assert_eq!(load(dir.path()), writable(settings));
        assert_eq!(peek_look(dir.path()).theme, ThemeChoice::HighContrast);
        // An added value: the file keeps the version it had.
        assert_eq!(SETTINGS_VERSION, 3);
        assert!(text.contains("version = 3\n"), "{text}");

        let older: Older = toml::from_str(&text).expect("an older build reads it");
        assert_eq!(older.theme, Before::System);
        for (theme, before) in [("light", Before::Light), ("dark", Before::Dark)] {
            let older: Older = toml::from_str(&format!("theme = \"{theme}\"\n")).expect("read");
            assert_eq!(older.theme, before);
        }
    }

    /// THEME-02: every choice comes back from the file; an older build reads the nearest plain theme
    /// from `theme`, keeps `theme_preset` as it is, and counts once it changed `theme`.
    #[test]
    fn a_theme_of_light_round_trips_beside_the_word_an_older_build_knows() {
        let dir = tempfile::tempdir().expect("a temp dir");
        for theme in ThemeChoice::ALL {
            let settings = Settings {
                theme,
                ..Settings::default()
            };
            settings.save(dir.path()).expect("saved");
            assert_eq!(load(dir.path()), writable(settings.clone()), "{theme:?}");
            assert_eq!(peek_look(dir.path()).theme, theme);
            let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).expect("read");
            let word = match theme {
                ThemeChoice::System | ThemeChoice::Glow | ThemeChoice::Own => "system",
                ThemeChoice::Light
                | ThemeChoice::Hologram
                | ThemeChoice::Dew
                | ThemeChoice::Moon
                | ThemeChoice::Dawn => "light",
                ThemeChoice::HighContrast => "high-contrast",
                _ => "dark",
            };
            assert!(text.contains(&format!("theme = \"{word}\"\n")), "{text}");
            // What the older build does when the user chooses 고대비, or 밝게, there.
            for (now, chosen) in [
                ("high-contrast", ThemeChoice::HighContrast),
                ("light", ThemeChoice::Light),
            ] {
                if word != now {
                    let there = format!("theme = \"{word}\"");
                    let edited = text.replace(&there, &format!("theme = \"{now}\""));
                    std::fs::write(dir.path().join(FILE_NAME), edited).expect("written");
                    assert_eq!(load(dir.path()).settings.theme, chosen, "{theme:?} {now}");
                }
            }
        }
    }

    /// Who never chose a theme gets 빛, and who chose one keeps it: also from a file with a
    /// preset, or a motion, of a later version.
    #[test]
    fn who_never_chose_a_theme_gets_the_light() {
        let read = |text: &str| {
            let dir = tempfile::tempdir().expect("a temp dir");
            std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
            load(dir.path()).settings.look()
        };
        assert_eq!(read("version = 3\n").theme, ThemeChoice::Glow);
        assert_eq!(
            read("version = 3\ntheme = \"system\"\n").theme,
            ThemeChoice::Glow
        );
        assert_eq!(read("version = 3\ntheme = 7\n").theme, ThemeChoice::Glow);
        assert_eq!(
            read("version = 3\ntheme = \"light\"\n").theme,
            ThemeChoice::Light
        );
        assert_eq!(
            read("version = 3\ntheme = \"dark\"\n").theme,
            ThemeChoice::Dark
        );
        let later = "version = 3\ntheme = \"dark\"\ntheme_preset = \"ember\"\n";
        assert_eq!(read(later).theme, ThemeChoice::Dark);
        assert_eq!(
            read("version = 3\nlight_motion = \"wild\"\n").motion,
            Motion::Flowing
        );
        assert_eq!(
            read("version = 3\nlight_motion = \"still\"\n").motion,
            Motion::Still
        );
    }

    /// THEME-07: the density and the size of the text are added keys: they round-trip, a file
    /// without them (0.4.0) is normal and 100 %, they are not written while they are, and the
    /// file's version stays.
    #[test]
    fn the_density_and_the_size_of_the_text_round_trip_as_added_keys() {
        let dir = tempfile::tempdir().expect("a temp dir");
        for density in Density::ALL {
            for font_scale in FontScale::ALL {
                let settings = Settings {
                    density,
                    font_scale,
                    ..Settings::default()
                };
                settings.save(dir.path()).expect("saved");
                let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).expect("read");
                let word = match density {
                    Density::Compact => Some("compact"),
                    Density::Normal => None,
                    Density::Roomy => Some("roomy"),
                };
                assert_eq!(
                    text.contains("density ="),
                    word.is_some(),
                    "written only when not normal: {text}"
                );
                if let Some(word) = word {
                    assert!(text.contains(&format!("density = \"{word}\"\n")), "{text}");
                }
                let percent = font_scale.percent();
                assert_eq!(text.contains("font_scale ="), percent != 100, "{text}");
                if percent != 100 {
                    assert!(
                        text.contains(&format!("font_scale = {percent}\n")),
                        "{text}"
                    );
                }
                assert!(text.contains("version = 3\n"), "{text}");
                assert_eq!(load(dir.path()), writable(settings));
                let look = peek_look(dir.path());
                assert_eq!((look.density, look.font_scale), (density, font_scale));
            }
        }
        assert_eq!(SETTINGS_VERSION, 3);
        // 0.4.0's file has neither key.
        std::fs::write(
            dir.path().join(FILE_NAME),
            "version = 2\ntheme = \"dark\"\n",
        )
        .expect("written");
        let loaded = load(dir.path()).settings;
        assert_eq!(
            (loaded.density, loaded.font_scale),
            (Density::Normal, FontScale::Normal)
        );
        assert_eq!(
            [90, 100, 115, 130].map(FontScale::of_percent),
            FontScale::ALL.map(Some)
        );
        assert_eq!(FontScale::of_percent(120), None);
    }

    /// A density or a size of text this version does not know (a newer version's, or a hand's)
    /// reads as normal and 100 %, one key at a time, and the file is not backed up for it.
    #[test]
    fn a_density_or_a_size_of_text_it_does_not_know_falls_back_without_a_backup() {
        let dir = tempfile::tempdir().expect("a temp dir");
        for (odd, density, font_scale) in [
            (
                "density = \"cosy\"\nfont_scale = 130\n",
                Density::Normal,
                FontScale::Largest,
            ),
            (
                "density = \"roomy\"\nfont_scale = 120\n",
                Density::Roomy,
                FontScale::Normal,
            ),
            (
                "density = 2\nfont_scale = \"large\"\n",
                Density::Normal,
                FontScale::Normal,
            ),
            (
                "density = \"Compact\"\nfont_scale = 90.0\n",
                Density::Normal,
                FontScale::Normal,
            ),
            (
                "density = \"compact\"\nfont_scale = -100\n",
                Density::Compact,
                FontScale::Normal,
            ),
        ] {
            std::fs::write(
                dir.path().join(FILE_NAME),
                format!("{odd}theme = \"dark\"\n"),
            )
            .expect("written");
            let loaded = load(dir.path());
            assert!(loaded.writable, "{odd}");
            assert_eq!(loaded.backup, None, "{odd}");
            assert_eq!(backups(dir.path()), Vec::<String>::new(), "{odd}");
            let settings = loaded.settings;
            assert_eq!(settings.theme, ThemeChoice::Dark, "{odd}");
            assert_eq!(
                (settings.density, settings.font_scale),
                (density, font_scale),
                "{odd}"
            );
            let look = peek_look(dir.path());
            assert_eq!(
                (look.density, look.font_scale),
                (density, font_scale),
                "{odd}"
            );
        }
    }

    /// The language (I18N-01): `system`, `ko` or `en`; a file without the key (0.4.0) follows
    /// the system, and a value this version does not know does too, without a backup.
    #[test]
    fn the_language_is_read_leniently_and_written_only_when_chosen() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let file = dir.path().join(FILE_NAME);
        assert_eq!(peek_language(dir.path()), LanguageChoice::System);
        assert!(!file.exists());
        for (text, language) in [
            ("theme = \"dark\"\n", LanguageChoice::System),
            ("language = \"system\"\n", LanguageChoice::System),
            ("language = \"ko\"\n", LanguageChoice::Ko),
            ("language = \"en\"\n", LanguageChoice::En),
            ("language = \"fr\"\n", LanguageChoice::System),
            ("language = \"EN\"\n", LanguageChoice::System),
            ("language = 1\n", LanguageChoice::System),
        ] {
            std::fs::write(&file, text).expect("written");
            assert_eq!(peek_language(dir.path()), language, "{text}");
            let loaded = load(dir.path());
            assert!(loaded.writable && loaded.backup.is_none(), "{text}");
            assert_eq!(backups(dir.path()), Vec::<String>::new(), "{text}");
            assert_eq!(loaded.settings.language, language, "{text}");
        }
        // The peek leaves a broken file where it is: the instance that holds the lock sets it
        // aside, once.
        let broken = "language = \"en\"\npanes = [[[[\n";
        std::fs::write(&file, broken).expect("written");
        assert_eq!(peek_language(dir.path()), LanguageChoice::System);
        assert_eq!(std::fs::read_to_string(&file).expect("read"), broken);
        assert_eq!(backups(dir.path()), Vec::<String>::new());
        // Written only when a language is chosen, and read back as it was.
        let system = Settings::default().to_text().expect("text");
        assert!(!system.contains("language"), "{system}");
        for language in [LanguageChoice::Ko, LanguageChoice::En] {
            let text = Settings {
                language,
                ..Settings::default()
            }
            .to_text()
            .expect("text");
            std::fs::write(&file, &text).expect("written");
            assert_eq!(load(dir.path()).settings.language, language, "{text}");
        }
        assert!(
            Settings {
                language: LanguageChoice::En,
                ..Settings::default()
            }
            .to_text()
            .expect("text")
            .contains("language = \"en\"")
        );
    }

    #[test]
    fn a_save_that_fails_leaves_no_temp_file() {
        let dir = tempfile::tempdir().expect("a temp dir");
        // A folder in the place of the file: the rename cannot replace it.
        std::fs::create_dir(dir.path().join(FILE_NAME)).expect("made");
        std::fs::write(dir.path().join(FILE_NAME).join("x"), "x").expect("written");
        assert!(full(dir.path()).save(dir.path()).is_err());
        assert!(!FILE.temp_path(dir.path()).exists());
    }
}
