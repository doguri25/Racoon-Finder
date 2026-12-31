//! `[light]` of a token file: the light behind the panes, and the glass over it. A theme without
//! the section (밝게, 어둡게, 고대비) has neither, and its screens are as they were.

use super::{Rgba, Section, ThemeError};
use crate::light::hue::Hue;

/// What `[light]` says. `docs/ux/themes.md` says what each key means.
#[derive(Clone, Debug, PartialEq)]
pub struct LightTokens {
    /// The color of the light a folder's items give, by their kind.
    pub folder: Rgba,
    pub picture: Rgba,
    pub video: Rgba,
    pub sound: Rgba,
    pub document: Rgba,
    pub code: Rgba,
    pub archive: Rgba,
    pub other: Rgba,
    /// Around the active pane, in the chosen tab and in the band of a selected item: from one
    /// end to the other.
    pub glow: [Rgba; 3],
    /// The light that runs from pane to pane while a job copies, and rises in the target.
    pub stream: [Rgba; 3],
    /// What is written on the glow: the chosen tab.
    pub glow_text: Rgba,
    /// How strong the lights of a full folder are, from 0 to 1, as every strength here.
    pub power: f32,
    /// The tall soft lights that hang over a folder's strongest.
    pub curtains: f32,
    /// The two thin beams that cross the window.
    pub beams: f32,
    /// How many items there are, written large behind the list.
    pub number: f32,
    /// The small lights, one for each item.
    pub motes: f32,
    pub glow_power: f32,
    /// The far lights at the window's corners.
    pub wash: f32,
    /// The light along a row of a list, as long as its file is large.
    pub trail: f32,
    /// How much of the light the glass keeps back (`panel` lies over it this strong): of a pane,
    /// of the active one, and of the toolbar, the sidebar and what lies beside the panes.
    pub pane: f32,
    pub pane_active: f32,
    pub bar: f32,
}

/// The keys of `[light]`.
const LIGHT_KEYS: &[&str] = &[
    "folder",
    "picture",
    "video",
    "sound",
    "document",
    "code",
    "archive",
    "other",
    "glow-start",
    "glow-middle",
    "glow-end",
    "stream-start",
    "stream-middle",
    "stream-end",
    "glow-text",
    "power",
    "curtains",
    "beams",
    "number",
    "motes",
    "trail",
    "glow-power",
    "wash",
    "pane",
    "pane-active",
    "bar",
];

impl LightTokens {
    /// The color of the light of `hue`.
    pub fn of(&self, hue: Hue) -> Rgba {
        match hue {
            Hue::Folder => self.folder,
            Hue::Picture => self.picture,
            Hue::Video => self.video,
            Hue::Sound => self.sound,
            Hue::Document => self.document,
            Hue::Code => self.code,
            Hue::Archive => self.archive,
            Hue::Other => self.other,
        }
    }

    /// The band behind a selected item, from one end to the other: the glow over `panel`, as strong
    /// as `selection` is opaque. It hides nearly all of the light under it, so that what is written
    /// on it reads wherever the item stands.
    pub fn band(&self, panel: Rgba, selection: Rgba) -> [Rgba; 3] {
        self.glow.map(|glow| Rgba {
            alpha: BAND,
            ..glow.over(panel, f32::from(selection.alpha) / 255.0)
        })
    }

    /// Takes the section out of `file`: none where the file has none; where it is there, every
    /// key must be.
    pub(super) fn take(file: &mut toml::Table) -> Result<Option<Self>, ThemeError> {
        if !file.contains_key("light") {
            return Ok(None);
        }
        let mut light = Section::take(file, "light", LIGHT_KEYS)?;
        Ok(Some(Self {
            folder: light.color("folder")?,
            picture: light.color("picture")?,
            video: light.color("video")?,
            sound: light.color("sound")?,
            document: light.color("document")?,
            code: light.color("code")?,
            archive: light.color("archive")?,
            other: light.color("other")?,
            glow: light.three(["glow-start", "glow-middle", "glow-end"])?,
            stream: light.three(["stream-start", "stream-middle", "stream-end"])?,
            glow_text: light.color("glow-text")?,
            power: light.number("power", &SHARES)?,
            curtains: light.number("curtains", &SHARES)?,
            beams: light.number("beams", &SHARES)?,
            number: light.number("number", &SHARES)?,
            motes: light.number("motes", &SHARES)?,
            glow_power: light.number("glow-power", &SHARES)?,
            wash: light.number("wash", &SHARES)?,
            trail: light.number("trail", &SHARES)?,
            pane: light.number("pane", &SHARES)?,
            pane_active: light.number("pane-active", &SHARES)?,
            bar: light.number("bar", &SHARES)?,
        }))
    }
}

/// How opaque the band of a selected item is.
const BAND: u8 = 235;

/// The strengths of `[light]`.
const SHARES: std::ops::RangeInclusive<f32> = 0.0..=1.0;

impl Section {
    /// The colors of three keys.
    fn three(&mut self, keys: [&str; 3]) -> Result<[Rgba; 3], ThemeError> {
        let [start, middle, end] = keys;
        Ok([self.color(start)?, self.color(middle)?, self.color(end)?])
    }
}
