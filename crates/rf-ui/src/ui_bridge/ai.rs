//! What the screens of AI show: the settings window ([`ai_view`]) with the way of the keys through it
//! ([`ai_stop_after`]), and the lines of what goes out ([`SentLines`]).

use std::cell::RefCell;
use std::fmt;

use rf_ai::{Grade, Outgoing, Service};
use rf_core::{Os, VPath};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::ai::lines::{Line, Sent};
use crate::format::{location_text, short_path};
use crate::settings::NeverList;
use crate::state::{AppState, TroubleButton};
use crate::words;
use crate::{AiChoice, AiFolder, AiView, SentLine};

/// The qualities in the order that the window shows them in.
const GRADES: [Grade; 2] = [Grade::Good, Grade::Cheap];

/// How many characters of the path of a folder show: more are left out in the middle.
const FOLDER_CHARS: usize = 56;

/// The stops of the keys in the settings window, as `ui/ai-dialog.slint` numbers them.
mod stop {
    pub const SWITCH: i32 = 0;
    pub const COMPANY: i32 = 1;
    pub const PAGES: [i32; 3] = [2, 3, 4];
    pub const KEY: i32 = 5;
    pub const STAYS: i32 = 6;
    pub const SAVE: i32 = 7;
    pub const AGAIN: i32 = 8;
    pub const CHECK: i32 = 9;
    pub const FORGET: i32 = 10;
    pub const HELP: [i32; 2] = [11, 12];
    pub const PAID: i32 = 13;
    pub const GRADE: i32 = 14;
    pub const ADD: i32 = 15;
    pub const CLOSE: i32 = 16;
    /// The first folder's 빼기.
    pub const FOLDERS: i32 = 20;
}

/// The service that is the choice `at` of the window.
pub fn ai_service(at: i32) -> Option<Service> {
    Service::ALL.get(usize::try_from(at).ok()?).copied()
}

/// The quality that is the choice `at` of the window.
pub fn ai_grade(at: i32) -> Option<Grade> {
    GRADES.get(usize::try_from(at).ok()?).copied()
}

/// The settings window of AI, while it shows. `lasts`: a key can be stored here.
pub fn ai_view(state: &AppState, lasts: bool) -> Option<AiView> {
    let draft = state.ai_draft()?;
    let settings = state.ai_settings();
    let service = settings.service;
    let is_keyed = settings.has_key(service) && !draft.enters;
    let (note, buttons) = state
        .ai_note()
        .map_or_else(Default::default, |note| (note.text, note.buttons));
    let add = state.ai_folder_to_add();
    let folders = folders(state);
    let stops = stops(&Parts {
        can_switch: settings.never.is_known(),
        is_on: settings.on,
        is_keyed,
        lasts,
        helps: buttons.len(),
        is_gemini: service == Service::Gemini,
        folders: folders.len(),
        adds: add.is_some(),
    });
    let companies = Service::ALL.map(|service| (service.name(), words::ai_pick(service).into()));
    let grades = GRADES.map(|grade| {
        let price = words::ai_grade_price(service, grade);
        (words::ai_grade(grade), price)
    });
    let place = if lasts && draft.stays {
        words::ai_key_place(Os::CURRENT)
    } else {
        words::ai_key_this_run().to_owned()
    };
    Some(AiView {
        serial: draft.serial,
        on: settings.on,
        can_switch: settings.never.is_known(),
        switch_note: switch_note(state).into(),
        companies: choices(companies),
        company: place_in(&Service::ALL, &service),
        keyed: is_keyed,
        key_state: key_state(state).into(),
        step_pay: words::ai_step_pay(service).into(),
        step_key_note: words::ai_step_key(service).unwrap_or_default().into(),
        lasts,
        stays: draft.stays,
        place: place.into(),
        changing: state.ai_changing(),
        checking: state.ai_checking(),
        note: note.into(),
        good: state.ai_note_is_good(),
        buttons: trouble_buttons(&buttons),
        keeps: words::ai_keeps(service, state.ai_paid()).into(),
        gemini: service == Service::Gemini,
        paid: state.ai_paid(),
        grades: choices(grades),
        grade: place_in(&GRADES, &settings.grade),
        grade_note: words::ai_grade_note().into(),
        folders: list(folders),
        add: add.as_ref().map(folder_text).unwrap_or_default().into(),
        stops: list(stops),
    })
}

/// What is said below the switch: why it cannot be used, or that a key is still there.
fn switch_note(state: &AppState) -> &'static str {
    let settings = state.ai_settings();
    if !settings.never.is_known() {
        words::ai_never_broken()
    } else if !settings.on && !settings.keyed.is_empty() {
        words::ai_key_kept_off()
    } else {
        ""
    }
}

fn key_state(state: &AppState) -> &'static str {
    let settings = state.ai_settings();
    if settings.this_run.contains(&settings.service) {
        words::ai_key_this_run()
    } else if settings.has_key(settings.service) {
        words::ai_key_saved()
    } else {
        words::ai_key_none()
    }
}

/// The folders never sent, and which of them are not there.
fn folders(state: &AppState) -> Vec<AiFolder> {
    let NeverList::Known(folders) = &state.ai_settings().never else {
        return Vec::new();
    };
    let draft = state.ai_draft();
    let folders = folders.iter().map(|text| {
        let path = VPath::parse(text).ok();
        let is_missing = draft
            .zip(path.as_ref())
            .is_some_and(|(draft, path)| draft.is_missing(path));
        let missing = if is_missing {
            words::ai_never_missing()
        } else {
            ""
        };
        AiFolder {
            path: path
                .as_ref()
                .map_or_else(|| text.clone(), folder_text)
                .into(),
            missing: missing.into(),
        }
    });
    folders.collect()
}

fn folder_text(path: &VPath) -> String {
    short_path(&location_text(path), FOLDER_CHARS)
}

fn choices<const COUNT: usize>(of: [(&str, String); COUNT]) -> ModelRc<AiChoice> {
    list(of.map(|(name, note)| AiChoice {
        name: name.into(),
        note: note.into(),
    }))
}

fn list<T: Clone + 'static>(of: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(of.into_iter().collect::<VecModel<T>>())
}

fn place_in<T: PartialEq>(all: &[T], one: &T) -> i32 {
    let at = all.iter().position(|other| other == one);
    at.and_then(|at| i32::try_from(at).ok()).unwrap_or(0)
}

/// What there is in the window for the keys to stop at.
#[allow(
    clippy::struct_excessive_bools,
    reason = "each is a part of the window that is there or not"
)]
#[derive(Clone, Copy)]
struct Parts {
    can_switch: bool,
    is_on: bool,
    is_keyed: bool,
    lasts: bool,
    helps: usize,
    is_gemini: bool,
    folders: usize,
    adds: bool,
}

/// The stops of the window from the top down.
fn stops(parts: &Parts) -> Vec<i32> {
    let mut stops = Vec::new();
    stops.extend(parts.can_switch.then_some(stop::SWITCH));
    if parts.is_on {
        stops.push(stop::COMPANY);
        if parts.is_keyed {
            stops.extend([stop::CHECK, stop::AGAIN, stop::FORGET]);
        } else {
            stops.extend(stop::PAGES);
            stops.push(stop::KEY);
            stops.extend(parts.lasts.then_some(stop::STAYS));
            stops.push(stop::SAVE);
        }
        stops.extend(stop::HELP.into_iter().take(parts.helps));
        stops.extend((parts.is_gemini && parts.is_keyed).then_some(stop::PAID));
        stops.push(stop::GRADE);
        stops.extend((stop::FOLDERS..).take(parts.folders));
    } else if parts.is_keyed {
        // A key that nobody uses any more can be deleted all the same.
        stops.push(stop::FORGET);
    }
    stops.extend(parts.adds.then_some(stop::ADD));
    stops.push(stop::CLOSE);
    stops
}

/// The stop that is `step` after `at` among `stops`, round the end. For one that is there no more what came
/// in its place counts ([`instead`]), which alone is given with `step` 0.
pub fn ai_stop_after(stops: &[i32], at: i32, step: i32) -> i32 {
    let here = instead(stops, at);
    let Ok(count) = i32::try_from(stops.len()) else {
        return here;
    };
    if step == 0 || count == 0 {
        return here;
    }
    let next = (place_in(stops, &here) + step).rem_euclid(count);
    let next = usize::try_from(next).ok().and_then(|next| stops.get(next));
    next.copied().unwrap_or(here)
}

/// `at` when it is among `stops`, or else what is there in its place: after a key was given what can be
/// done with it, and after it was deleted its field.
fn instead(stops: &[i32], at: i32) -> i32 {
    let wanted = match at {
        stop::SWITCH | stop::COMPANY => [stop::SWITCH, stop::ADD],
        2..=stop::SAVE => [stop::CHECK, stop::COMPANY],
        stop::AGAIN..=stop::PAID => [stop::CHECK, stop::KEY],
        // The one that was added is the last of them.
        stop::ADD => [stops.iter().copied().max().unwrap_or(at), stop::GRADE],
        stop::FOLDERS.. => [at - 1, stop::ADD],
        _ => [stop::SWITCH, stop::CLOSE],
    };
    let there = [at].into_iter().chain(wanted);
    let mut there = there
        .chain([stop::SWITCH])
        .filter(|stop| stops.contains(stop));
    there.next().unwrap_or(stop::CLOSE)
}

/// What goes out, as the lines of `SentText` in `ui/ai-parts.slint`. They are made as they come into sight.
pub struct SentLines {
    sent: RefCell<Sent>,
    notify: ModelNotify,
}

impl fmt::Debug for SentLines {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SentLines").finish_non_exhaustive()
    }
}

impl SentLines {
    pub fn new(sent: Sent) -> SentLines {
        SentLines {
            sent: RefCell::new(sent),
            notify: ModelNotify::default(),
        }
    }

    /// Unfolds the file `block`, or folds it again.
    pub fn flip(&self, block: i32) {
        if let Ok(block) = usize::try_from(block) {
            self.sent.borrow_mut().flip(block);
            self.notify.reset();
        }
    }
}

impl Model for SentLines {
    type Data = SentLine;

    fn row_count(&self) -> usize {
        self.sent.borrow().count()
    }

    fn row_data(&self, row: usize) -> Option<SentLine> {
        Some(match self.sent.borrow().line(row)? {
            Line::File {
                name,
                letters,
                is_open,
                block,
            } => SentLine {
                file: true,
                text: name.into(),
                letters: letters.into(),
                open: is_open,
                block: i32::try_from(block).unwrap_or(-1),
            },
            Line::Text(text) => SentLine {
                text: text.into(),
                ..SentLine::default()
            },
        })
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

/// What is said above all that goes out of `out`, for `SentText`.
pub fn ai_send_head(out: &Outgoing) -> ModelRc<SharedString> {
    list(words::ai_send_head(out).into_iter().map(SharedString::from))
}

/// The buttons of a line that says what went wrong, for `TroubleRow`.
pub fn trouble_buttons(buttons: &[TroubleButton]) -> ModelRc<SharedString> {
    let texts = buttons
        .iter()
        .map(|button| SharedString::from(button.text()));
    list(texts.collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Parts = Parts {
        can_switch: true,
        is_on: true,
        is_keyed: true,
        lasts: true,
        helps: 2,
        is_gemini: true,
        folders: 2,
        adds: true,
    };

    #[test]
    fn the_keys_go_round_what_is_there() {
        let all = stops(&ALL);
        assert_eq!(all, [0, 1, 9, 8, 10, 11, 12, 13, 14, 20, 21, 15, 16]);
        for (at, stop) in all.iter().enumerate() {
            let next = all[(at + 1) % all.len()];
            assert_eq!(ai_stop_after(&all, *stop, 1), next);
            assert_eq!(ai_stop_after(&all, next, -1), *stop);
            assert_eq!(ai_stop_after(&all, *stop, 0), *stop);
        }
        let without = stops(&Parts {
            is_keyed: false,
            helps: 0,
            folders: 0,
            ..ALL
        });
        assert_eq!(without, [0, 1, 2, 3, 4, 5, 6, 7, 14, 15, 16]);
    }

    /// What the keys were on is not there any more: they are on what came in its place.
    #[test]
    fn the_keys_stay_near_what_went() {
        let keyed = stops(&ALL);
        let without = stops(&Parts {
            is_keyed: false,
            helps: 0,
            ..ALL
        });
        // A key was kept, and it was deleted.
        assert_eq!(ai_stop_after(&keyed, stop::SAVE, 0), stop::CHECK);
        assert_eq!(ai_stop_after(&keyed, stop::KEY, 0), stop::CHECK);
        assert_eq!(ai_stop_after(&without, stop::FORGET, 0), stop::KEY);
        assert_eq!(ai_stop_after(&without, stop::HELP[0], 0), stop::KEY);
        // The last folder went, and the one that could be added is among them now.
        assert_eq!(ai_stop_after(&keyed, 22, 0), 21);
        let added = stops(&Parts { adds: false, ..ALL });
        assert_eq!(ai_stop_after(&added, stop::ADD, 0), 21);
        let none = stops(&Parts { folders: 0, ..ALL });
        assert_eq!(ai_stop_after(&none, 20, 0), stop::ADD);
    }

    /// While AI is off the keys reach the switch, the button that deletes a key and the one that closes.
    #[test]
    fn nothing_else_is_reached_while_it_is_off() {
        let off = Parts {
            is_on: false,
            helps: 0,
            adds: false,
            ..ALL
        };
        assert_eq!(stops(&off), [stop::SWITCH, stop::FORGET, stop::CLOSE]);
        // The list of folders cannot be read: it is made anew first.
        let broken = stops(&Parts {
            can_switch: false,
            is_keyed: false,
            adds: true,
            ..off
        });
        assert_eq!(broken, [stop::ADD, stop::CLOSE]);
        assert_eq!(ai_stop_after(&broken, stop::SWITCH, 0), stop::ADD);
    }
}
