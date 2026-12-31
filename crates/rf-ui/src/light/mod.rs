//! The light of the light themes (THEME-02): every folder has a light of its own, and what the app
//! does shows in it.
//!
//! - [`hue`] tells what a folder holds, roughly: the kinds that each have a color.
//! - [`sky`] makes the lights of a folder from its path and what it holds.
//! - [`stage`] knows what the light shows at a moment: the panes' lights, the ones they change
//!   from, the work that runs, and when nothing moves any more.
//! - [`paint`] draws that as a small picture, which the window stretches behind everything.
//!
//! None of it reads a clock, a disk or a setting: the controller's `Lamp` does, and has the only
//! timer. A theme without `[light]` has none of this. What the light tells is always told in
//! words elsewhere too (a notice, the job panel): the light is never the only one to say it.

pub mod hue;
pub mod paint;
pub mod sky;
pub mod stage;
