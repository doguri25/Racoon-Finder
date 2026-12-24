//! What a file says of itself, for the columns of a list (NAV-07) and for the names that rules give
//! (REN-03).

use std::time::Duration;

/// What is in a file besides its bytes. What the file does not say, or what could not be read of
/// it, is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The width and the height of a picture or a video in pixels, turned as it shows.
    pub size: Option<(u32, u32)>,
    /// When a photo was taken, by the camera's clock.
    pub taken: Option<Moment>,
    /// The camera that took a photo: its maker and model.
    pub camera: Option<Box<str>>,
    /// How long a sound or a video plays.
    pub length: Option<Duration>,
    pub title: Option<Box<str>>,
    pub artist: Option<Box<str>>,
    pub album: Option<Box<str>>,
    /// The number of a song in its album.
    pub track: Option<u32>,
    /// The pages of a document.
    pub pages: Option<u32>,
    /// The tags that Finder gave the item, which are read on their own.
    pub tags: Box<[Tag]>,
}

/// A tag that Finder gave an item (macOS): its name, and the color that shows for it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Tag {
    pub name: Box<str>,
    pub color: TagColor,
}

/// The color of a tag. A tag may have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagColor {
    None,
    Gray,
    Green,
    Purple,
    Blue,
    Yellow,
    Red,
    Orange,
}

impl TagColor {
    /// The color that Finder keeps as `number`; none for a number that is no color's.
    pub fn of(number: u8) -> TagColor {
        match number {
            1 => TagColor::Gray,
            2 => TagColor::Green,
            3 => TagColor::Purple,
            4 => TagColor::Blue,
            5 => TagColor::Yellow,
            6 => TagColor::Red,
            7 => TagColor::Orange,
            _ => TagColor::None,
        }
    }
}

/// A date and a time of a camera's clock, which knows no time zone. Earlier ones are less.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Moment {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}
