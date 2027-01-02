//! The settings of AI (보기 ▸ 설정 ▸ AI…, AI-01 to AI-04), and what every screen says when a service gives no
//! answer.
//!
//! What was chosen is every window's ([`AiSettings`]), and what the settings window shows beside it is its
//! own ([`AiDraft`]): what became of a key, and what is under way. **A key is in neither.** It goes from its
//! field to a worker at once ([`AppState::ai_key_given`]), and comes back as what became of it.
//!
//! What comes back counts for the service it was asked for: what became of its key is told to the settings
//! whether the window is open or not, and the line that says so shows where that service is the chosen one.
//! A check that is no longer wanted, as another service was chosen or the window closed, is told nothing.
//!
//! Another window can cover the settings, as the question before the end does, and give them back as they
//! were. So what a person presses is for the settings that show, and what a worker or another main window
//! brings is for them wherever they are ([`AppState::ai_kept_draft`]).

use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, Zoned};
use rf_ai::{BadKeyText, Checked, Cost, Grade, Page, Service, To, Trouble, model};
use rf_core::VPath;

use super::{AppState, Effect};
use crate::ai::desk::{Given, Kept, NoAnswer};
use crate::ai::never;
use crate::dialogs::Modal;
use crate::format::style;
use crate::settings::{AiSettings, NeverList};
use crate::words;

/// The clock of the services whose day ends at midnight in the west of America. Its rule is written out, as
/// not every system has a list of zones, and a look for one would be a look at the disk.
const PACIFIC: &str = "PST8PDT,M3.2.0,M11.1.0";

/// What the state keeps of AI.
#[derive(Clone, Debug, Default)]
pub(super) struct AiWork {
    settings: AiSettings,
    /// The number of the settings window that opened last.
    serial: i32,
    /// The number of what was asked of a worker last.
    asked: u64,
    /// How many keys are being kept or forgotten, or have it noted what they cost. The system may ask the
    /// person about each, for as long as they like, and so it is counted here: the window can close meanwhile.
    changes: usize,
}

/// What the settings window of AI shows beside the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiDraft {
    /// Another one for each time the window opens.
    pub serial: i32,
    /// 이 컴퓨터에 저장 is on.
    pub stays: bool,
    /// 키 다시 넣기 was pressed: the field shows though there is a key.
    pub enters: bool,
    /// The key of Gemini is one that is paid for. Until that is known it counts as a free one.
    is_paid: bool,
    /// The number of the check that is waited for.
    checks: Option<u64>,
    /// What became of the key of a service, or of the look at it.
    note: Option<(Service, Note)>,
    /// Those of the folders never sent that are not there.
    missing: Vec<VPath>,
    /// What was asked about the folders and the key has this number. An older answer says nothing.
    looks: u64,
}

/// What is said about a key. Its text is made when it shows, in the language and for the grade of then.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Note {
    Odd,
    Admin,
    /// It was given. It looks like a key of `other`.
    Given {
        given: Given,
        other: Option<Service>,
    },
    NotForgotten,
    NotNoted,
    /// The service knows it, and has these models for it.
    Checked {
        has: Option<Vec<Grade>>,
        answers: Result<(), Trouble>,
    },
    NoKey,
    KeyKept,
    MustAsk,
    Trouble(Trouble),
}

/// A line that says what went wrong, with the buttons that help.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TroubleLine {
    /// Empty: there is nothing to say.
    pub text: String,
    pub buttons: Vec<TroubleButton>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TroubleButton {
    /// The settings window of AI.
    Settings,
    /// A page of the service in the browser.
    Page(Page),
    /// The system may ask about the key now.
    GoOn,
    /// Another model, which is asked from then on for this one thing.
    UseModel { grade: Grade, spare: bool },
}

/// What the controller does for the settings of AI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AiTask {
    /// AI was switched on ([`Desk::open`](crate::ai::desk::Desk::open)).
    Open,
    /// It was switched off: nothing goes any more.
    Close,
    /// The settings are others now, for every window.
    Share,
    /// The same, and the key of this service is another one or gone, which the settings do not always tell.
    KeyIsOther(Service),
    Forget(Service),
    /// Note beside the key of Gemini whether it is paid for.
    Bill(bool),
    /// Look on a worker with `key` whether that of Gemini is paid for ([`AppState::ai_paid_known`]), and which
    /// of the `folders` are not there ([`AppState::ai_missing_known`]).
    Look {
        number: u64,
        key: bool,
        folders: Vec<String>,
    },
    /// Ask `service` on a worker whether its key is right; then [`AppState::ai_checked`].
    Check {
        number: u64,
        service: Service,
        may_ask: bool,
    },
    StopCheck,
    /// Show a page of the service in the browser.
    Browse(Service, Page),
}

impl TroubleButton {
    pub fn text(self) -> &'static str {
        match self {
            TroubleButton::Settings => words::ai_settings_open(),
            TroubleButton::Page(page) => words::ai_page(page),
            TroubleButton::GoOn => words::ai_key_go_on(),
            TroubleButton::UseModel { .. } => words::ai_use_it(),
        }
    }
}

impl TroubleLine {
    fn new(text: impl Into<String>, buttons: &[TroubleButton]) -> TroubleLine {
        TroubleLine {
            text: text.into(),
            buttons: buttons.to_vec(),
        }
    }
}

/// What every screen says for `trouble` with `service`. `now` is the time here, in the zone of the person.
pub fn trouble_line(trouble: &NoAnswer, service: Service, now: &Zoned) -> TroubleLine {
    use TroubleButton::{GoOn, Settings};
    match trouble {
        NoAnswer::NoKey => TroubleLine::new(words::ai_no_key(), &[Settings]),
        NoAnswer::KeyKept => TroubleLine::new(words::ai_key_kept(), &[Settings]),
        NoAnswer::MustAsk => TroubleLine::new(words::ai_key_asks(), &[GoOn, Settings]),
        NoAnswer::Changed(_) => TroubleLine::new(words::ai_changed(), &[]),
        NoAnswer::Trouble(trouble) => trouble_of(*trouble, service, now),
    }
}

fn trouble_of(trouble: Trouble, service: Service, now: &Zoned) -> TroubleLine {
    let buttons: &[TroubleButton] = match trouble {
        Trouble::BadKey | Trouble::KeyScope | Trouble::Retention | Trouble::NoModel => {
            &[TroubleButton::Settings]
        }
        Trouble::NoCredit | Trouble::NoBilling => &[TroubleButton::Page(Page::Billing)],
        Trouble::SpendLimit => &[TroubleButton::Page(Page::Limits)],
        _ => &[],
    };
    let again = if trouble == Trouble::DayQuota {
        next_day(now)
    } else {
        String::new()
    };
    TroubleLine::new(words::ai_trouble(trouble, service, &again), buttons)
}

/// The time of the day, by the clock of `now`, at which the next day of the services begins.
fn next_day(now: &Zoned) -> String {
    let there = TimeZone::posix(PACIFIC).unwrap_or(TimeZone::UTC);
    let midnight = now
        .with_time_zone(there)
        .checked_add(1.day())
        .and_then(|tomorrow| tomorrow.start_of_day());
    let here = midnight.map_or_else(
        |_| now.clone(),
        |midnight| midnight.with_time_zone(now.time_zone().clone()),
    );
    style().time(here.datetime())
}

/// The model that is offered when that of `to` is not there ([`Trouble::NoModel`]), as a question with its
/// button: the good one for the cheap one, and another one for the good one. `cost` tells what the same costs
/// with the model of another `To`. `None`: there is none to offer, and [`trouble_line`] says so.
pub fn another_model(to: To, cost: impl FnOnce(To) -> Option<Cost>) -> Option<TroubleLine> {
    let offer = match (to.grade, to.spare) {
        (Grade::Cheap, _) => To {
            grade: Grade::Good,
            spare: false,
            ..to
        },
        (Grade::Good, false) => To { spare: true, ..to },
        (Grade::Good, true) => return None,
    };
    let model = model(offer.service, offer.grade, offer.spare)?;
    let text = if offer.spare {
        words::ai_no_good(model, cost(offer))
    } else {
        words::ai_no_cheap(cost(offer))
    };
    let (grade, spare) = (offer.grade, offer.spare);
    Some(TroubleLine::new(
        text,
        &[TroubleButton::UseModel { grade, spare }],
    ))
}

impl AiDraft {
    /// The window as it opens.
    fn new(serial: i32) -> AiDraft {
        AiDraft {
            serial,
            stays: true,
            enters: false,
            is_paid: false,
            checks: None,
            note: None,
            missing: Vec::new(),
            looks: 0,
        }
    }

    /// The check is not wanted any more: says so to the worker, when there is one.
    fn leave_check(&mut self) -> Option<Effect> {
        let number = self.checks.take();
        number.map(|_| Effect::Ai(AiTask::StopCheck))
    }

    /// Whether `folder`, one of those never sent, was not there when it was looked for.
    pub fn is_missing(&self, folder: &VPath) -> bool {
        self.missing.contains(folder)
    }
}

impl AppState {
    /// What was chosen about AI.
    pub fn ai_settings(&self) -> &AiSettings {
        &self.ai.settings
    }

    /// AI can be used: what belongs to it shows in the menus and windows.
    pub fn ai_ready(&self) -> bool {
        self.ai.settings.is_ready()
    }

    /// Takes the settings as they were saved, or as another window changed them. With another service or
    /// without its key, or with AI off, a check that this window waits for is of no use any more, and
    /// neither is what was said of the key.
    pub fn set_ai_settings(&mut self, settings: AiSettings) -> Vec<Effect> {
        if settings == self.ai.settings {
            return Vec::new();
        }
        let before = std::mem::replace(&mut self.ai.settings, settings);
        let now = &self.ai.settings;
        let is_other = now.service != before.service
            || now.may_go() != before.may_go()
            || now.has_key(now.service) != before.has_key(now.service);
        let is_looked_at = is_other || now.never != before.never || now.keyed != before.keyed;
        let Some(draft) = self.ai_kept_draft() else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if is_other {
            draft.enters = false;
            draft.is_paid = false;
            draft.note = None;
            effects.extend(draft.leave_check());
        }
        if is_looked_at {
            effects.extend(self.ai_look());
        }
        effects
    }

    /// Another window kept a key for `service` or took the one there was, and the `settings` are these now.
    /// What was said of the key before is not so of this one, a check of it is of no use, and it counts as a
    /// free one until the look says otherwise.
    pub fn ai_key_is_other(&mut self, service: Service, settings: AiSettings) -> Vec<Effect> {
        let mut effects = self.set_ai_settings(settings);
        let is_asked = self.ai.settings.service == service;
        let Some(draft) = self.ai_kept_draft() else {
            return effects;
        };
        draft.note.take_if(|(of, _)| *of == service);
        if is_asked {
            draft.is_paid = false;
            effects.extend(draft.leave_check());
            effects.extend(self.ai_look());
        }
        effects
    }

    /// The settings window of AI, when it shows.
    pub fn ai_draft(&self) -> Option<&AiDraft> {
        match &self.modal {
            Some(Modal::Ai(draft)) => Some(draft),
            _ => None,
        }
    }

    fn ai_draft_mut(&mut self) -> Option<&mut AiDraft> {
        match &mut self.modal {
            Some(Modal::Ai(draft)) => Some(draft),
            _ => None,
        }
    }

    /// The settings window of AI, wherever it is: it shows, it waits behind another window, or it is kept
    /// aside while the app may be about to end. It can come back from there, and would wait for good for
    /// what it was not told.
    fn ai_kept_draft(&mut self) -> Option<&mut AiDraft> {
        let windows = self.modal.iter_mut().chain(&mut self.later);
        let aside = self.install_stash.iter_mut().chain(&mut self.removal_stash);
        windows.chain(aside).find_map(|window| match window {
            Modal::Ai(draft) => Some(&mut **draft),
            _ => None,
        })
    }

    /// The settings window of AI, from the menu or from a window that is open here. That one waits behind it,
    /// and comes back as it was.
    pub fn open_ai_settings(&mut self) -> Vec<Effect> {
        if self.quitting || self.ai_draft().is_some() {
            return Vec::new();
        }
        if let Some(mut window) = self.modal.take() {
            // Its fields are made anew when it shows again, and take what it opened with.
            if let Modal::Search(search) = &mut window {
                search.initial = search.form.clone();
            }
            self.later.push_front(window);
        }
        self.ai.serial = self.ai.serial.wrapping_add(1);
        self.modal = Some(Modal::Ai(Box::new(AiDraft::new(self.ai.serial))));
        self.ai_look()
    }

    /// The same from a window of its own, over which it cannot show: here it does, unless something is asked
    /// here already. Then this is false, and that window says so ([`words::ai_settings_busy`]). What there is
    /// to look at is asked with [`AppState::ai_look`].
    pub fn ask_ai_settings(&mut self) -> bool {
        if self.quitting || self.modal.is_some() {
            return false;
        }
        self.ai.serial = self.ai.serial.wrapping_add(1);
        self.modal = Some(Modal::Ai(Box::new(AiDraft::new(self.ai.serial))));
        true
    }

    /// The window closes, or goes with the last main window: the check it waits for stops. What is being done
    /// to a key goes on.
    pub(super) fn ai_closing(&mut self) -> Vec<Effect> {
        let draft = self.ai_kept_draft();
        draft.and_then(AiDraft::leave_check).into_iter().collect()
    }

    /// Asks a worker what the window shows and only the disk and the store know. Nothing while AI is off. What
    /// was asked before says nothing any more.
    pub fn ai_look(&mut self) -> Vec<Effect> {
        let settings = &self.ai.settings;
        let folders = match &settings.never {
            NeverList::Known(folders) if settings.may_go() => folders.clone(),
            _ => Vec::new(),
        };
        let key = settings.is_ready() && settings.service == Service::Gemini;
        let number = self.ai.asked + 1;
        let Some(draft) = self.ai_kept_draft() else {
            return Vec::new();
        };
        draft.looks = number;
        self.ai.asked = number;
        if folders.is_empty() && !key {
            return Vec::new();
        }
        vec![Effect::Ai(AiTask::Look {
            number,
            key,
            folders,
        })]
    }

    /// The look with this `number` found whether the key of Gemini is paid for.
    pub fn ai_paid_known(&mut self, number: u64, is_paid: bool) {
        // What is being noted now is newer than what was read.
        let is_changing = self.ai_changing();
        if let Some(draft) = self.ai_kept_draft()
            && draft.looks == number
            && !is_changing
        {
            draft.is_paid = is_paid;
        }
    }

    /// The look with this `number` found that these of the folders never sent are not there.
    pub fn ai_missing_known(&mut self, number: u64, missing: Vec<VPath>) {
        if let Some(draft) = self.ai_kept_draft()
            && draft.looks == number
        {
            draft.missing = missing;
        }
    }

    /// Something is being done to a key, which the system may ask the person about: nothing else is.
    pub fn ai_changing(&self) -> bool {
        self.ai.changes > 0
    }

    /// The key that `service` is asked with is paid for, as far as the window knows. Of Gemini alone.
    pub fn ai_paid(&self) -> bool {
        let has_key = self.ai.settings.has_key(Service::Gemini);
        has_key && self.ai_draft().is_some_and(|draft| draft.is_paid)
    }

    /// A check runs.
    pub fn ai_checking(&self) -> bool {
        self.ai_draft().is_some_and(|draft| draft.checks.is_some())
    }

    /// Switches AI on, or off. It stays off while nobody knows which folders are never sent.
    pub fn ai_switched(&mut self) -> Vec<Effect> {
        let settings = &mut self.ai.settings;
        if settings.on {
            settings.switch_off();
            let stop = self.ai_draft_mut().and_then(|draft| {
                draft.note = None;
                draft.enters = false;
                draft.leave_check()
            });
            let off = [AiTask::Close, AiTask::Share].map(Effect::Ai);
            return stop.into_iter().chain(off).collect();
        }
        if !settings.never.is_known() {
            return Vec::new();
        }
        settings.on = true;
        let mut effects = vec![Effect::Ai(AiTask::Open)];
        effects.extend(self.ai_changed());
        effects
    }

    /// Another service is the one that is asked.
    pub fn ai_service_chosen(&mut self, service: Service) -> Vec<Effect> {
        let settings = &mut self.ai.settings;
        if !settings.on || settings.service == service {
            return Vec::new();
        }
        settings.service = service;
        let stop = self.ai_draft_mut().and_then(|draft| {
            draft.enters = false;
            draft.is_paid = false;
            draft.leave_check()
        });
        let mut effects: Vec<Effect> = stop.into_iter().collect();
        effects.extend(self.ai_changed());
        effects
    }

    pub fn ai_grade_chosen(&mut self, grade: Grade) -> Vec<Effect> {
        if !self.ai.settings.on || self.ai.settings.grade == grade {
            return Vec::new();
        }
        self.ai.settings.grade = grade;
        vec![Effect::Ai(AiTask::Share)]
    }

    /// 이 컴퓨터에 저장 is the other way round.
    pub fn ai_stays_flipped(&mut self) {
        if let Some(draft) = self.ai_draft_mut() {
            draft.stays = !draft.stays;
        }
    }

    /// 키 다시 넣기: the field for a key shows again. The key that is there stays until another is kept.
    pub fn ai_enters(&mut self) -> Vec<Effect> {
        if !self.ai.settings.on || self.ai_changing() {
            return Vec::new();
        }
        let Some(draft) = self.ai_draft_mut() else {
            return Vec::new();
        };
        draft.enters = true;
        draft.note = None;
        draft.leave_check().into_iter().collect()
    }

    /// What was typed is no key.
    pub fn ai_key_refused(&mut self, why: BadKeyText) {
        let service = self.ai.settings.service;
        let note = match why {
            BadKeyText::Empty => None,
            BadKeyText::Admin => Some((service, Note::Admin)),
            BadKeyText::Odd | BadKeyText::TooLong => Some((service, Note::Odd)),
        };
        if let Some(draft) = self.ai_draft_mut() {
            draft.note = note;
        }
    }

    /// A key was given for the chosen service: for whom it is kept, and whether it stays when the app ends.
    /// `None`: nothing is kept now.
    pub fn ai_key_given(&mut self) -> Option<(Service, bool)> {
        let service = self.ai.settings.service;
        if !self.ai.settings.may_go() || self.ai_changing() {
            return None;
        }
        let draft = self.ai_draft_mut()?;
        draft.note = None;
        let stays = draft.stays;
        self.ai.changes += 1;
        Some((service, stays))
    }

    /// This became of the key that was given for `service`, which looks like one of `other`.
    pub fn ai_key_kept(
        &mut self,
        service: Service,
        given: Given,
        other: Option<Service>,
    ) -> Vec<Effect> {
        self.ai_change_ended();
        self.ai.settings.key_kept(service, given);
        // Off for what was given before it was switched off: the keys of this run are forgotten.
        if !self.ai.settings.on {
            self.ai.settings.this_run.clear();
        }
        if let Some(draft) = self.ai_kept_draft() {
            draft.enters = false;
            // A new one is a free one until the person says otherwise.
            draft.is_paid = false;
            draft.note = Some((service, Note::Given { given, other }));
        }
        self.ai_key_changed(service)
    }

    /// What was being done to a key is done.
    fn ai_change_ended(&mut self) {
        self.ai.changes = self.ai.changes.saturating_sub(1);
    }

    /// The settings are others: every window is told, and what they say of is looked at anew.
    fn ai_changed(&mut self) -> Vec<Effect> {
        let mut effects = vec![Effect::Ai(AiTask::Share)];
        effects.extend(self.ai_look());
        effects
    }

    /// The same, when it is the key of `service` that is another one or gone.
    fn ai_key_changed(&mut self, service: Service) -> Vec<Effect> {
        let mut effects = vec![Effect::Ai(AiTask::KeyIsOther(service))];
        effects.extend(self.ai_look());
        effects
    }

    /// 키 지우기, also while AI is off.
    pub fn ai_forget(&mut self) -> Vec<Effect> {
        let service = self.ai.settings.service;
        if !self.ai.settings.has_key(service) || self.ai_changing() {
            return Vec::new();
        }
        let Some(draft) = self.ai_draft_mut() else {
            return Vec::new();
        };
        let stop = draft.leave_check();
        draft.note = None;
        self.ai.changes += 1;
        let forget = Effect::Ai(AiTask::Forget(service));
        stop.into_iter().chain([forget]).collect()
    }

    /// The key of `service` is gone, or (`false`) the store has it still.
    pub fn ai_forgotten(&mut self, service: Service, is_gone: bool) -> Vec<Effect> {
        self.ai_change_ended();
        if is_gone {
            self.ai.settings.key_gone(service);
        } else {
            // It was forgotten in memory all the same.
            self.ai.settings.this_run.retain(|other| *other != service);
        }
        if let Some(draft) = self.ai_kept_draft() {
            draft.enters = false;
            draft.note = (!is_gone).then_some((service, Note::NotForgotten));
        }
        self.ai_key_changed(service)
    }

    /// 결제를 연결한 키입니다 is the other way round.
    pub fn ai_paid_flipped(&mut self) -> Vec<Effect> {
        let settings = &self.ai.settings;
        if !settings.is_ready() || settings.service != Service::Gemini || self.ai_changing() {
            return Vec::new();
        }
        let Some(draft) = self.ai_draft_mut() else {
            return Vec::new();
        };
        let stop = draft.leave_check();
        draft.is_paid = !draft.is_paid;
        draft.note = None;
        let bill = Effect::Ai(AiTask::Bill(draft.is_paid));
        self.ai.changes += 1;
        stop.into_iter().chain([bill]).collect()
    }

    /// Whether the key of Gemini is paid for could be noted or not (`is_noted`). What counts is looked at anew.
    pub fn ai_billed(&mut self, is_noted: bool) -> Vec<Effect> {
        self.ai_change_ended();
        if let Some(draft) = self.ai_kept_draft()
            && !is_noted
        {
            draft.is_paid = false;
            draft.note = Some((Service::Gemini, Note::NotNoted));
        }
        self.ai_look()
    }

    /// 키 확인, or with `may_ask` 계속: the person knows that the system asks about the key.
    pub fn ai_check(&mut self, may_ask: bool) -> Vec<Effect> {
        let settings = &self.ai.settings;
        let service = settings.service;
        let is_ready = settings.is_ready();
        let number = self.ai.asked + 1;
        if !is_ready || self.ai_changing() || self.ai_checking() {
            return Vec::new();
        }
        let Some(draft) = self.ai_draft_mut() else {
            return Vec::new();
        };
        draft.note = None;
        draft.checks = Some(number);
        self.ai.asked = number;
        vec![Effect::Ai(AiTask::Check {
            number,
            service,
            may_ask,
        })]
    }

    /// 멈추기.
    pub fn ai_check_stopped(&mut self) -> Vec<Effect> {
        self.ai_closing()
    }

    /// What the check with this `number` found out about the key of `service`. One that was stopped, or that
    /// another window or another choice has made old, says nothing.
    pub fn ai_checked(
        &mut self,
        number: u64,
        service: Service,
        found: Result<Checked, NoAnswer>,
    ) -> Vec<Effect> {
        let Some(draft) = self.ai_kept_draft() else {
            return Vec::new();
        };
        if draft.checks != Some(number) {
            return Vec::new();
        }
        draft.checks = None;
        let is_gone = matches!(found, Err(NoAnswer::NoKey));
        let note = match found {
            Ok(Checked { has, answers }) => Some(Note::Checked { has, answers }),
            Err(NoAnswer::NoKey) => Some(Note::NoKey),
            Err(NoAnswer::KeyKept) => Some(Note::KeyKept),
            Err(NoAnswer::MustAsk) => Some(Note::MustAsk),
            // Nothing that was shown is sent with a check.
            Err(NoAnswer::Changed(_) | NoAnswer::Trouble(Trouble::Stopped)) => None,
            Err(NoAnswer::Trouble(trouble)) => Some(Note::Trouble(trouble)),
        };
        draft.note = note.map(|note| (service, note));
        if is_gone {
            self.ai.settings.key_gone(service);
            return self.ai_key_changed(service);
        }
        Vec::new()
    }

    /// What the window says about the key of the chosen service.
    pub fn ai_note(&self) -> Option<TroubleLine> {
        let (service, note) = self.ai_draft()?.note.as_ref()?;
        if *service != self.ai.settings.service {
            return None;
        }
        let now = Timestamp::now().to_zoned(self.time_zone());
        let mut line = self.note_line(*service, note, &now);
        // This is the window of the settings.
        line.buttons
            .retain(|button| *button != TroubleButton::Settings);
        (!line.text.is_empty()).then_some(line)
    }

    fn note_line(&self, service: Service, note: &Note, now: &Zoned) -> TroubleLine {
        let plain = |text: &str| TroubleLine::new(text, &[]);
        match note {
            Note::Odd => plain(words::ai_key_odd()),
            Note::Admin => plain(words::ai_key_admin()),
            Note::NotForgotten => plain(words::ai_key_not_forgotten()),
            Note::NotNoted => plain(words::ai_paid_not_noted()),
            Note::Given { given, other } => plain(&given_text(*given, *other)),
            Note::NoKey => trouble_line(&NoAnswer::NoKey, service, now),
            Note::KeyKept => trouble_line(&NoAnswer::KeyKept, service, now),
            Note::MustAsk => trouble_line(&NoAnswer::MustAsk, service, now),
            Note::Trouble(trouble) => trouble_of(*trouble, service, now),
            Note::Checked { has, answers } => match answers {
                Err(Trouble::NoCredit) => TroubleLine {
                    text: words::ai_key_no_credit().to_owned(),
                    ..trouble_of(Trouble::NoCredit, service, now)
                },
                Err(trouble) => trouble_of(*trouble, service, now),
                Ok(()) => match self.ai_lacks(has.as_deref()) {
                    Some(grade) => plain(&words::ai_key_lacks(grade)),
                    None => plain(words::ai_key_works()),
                },
            },
        }
    }

    /// The grade whose model is not among those that the key `has`: the chosen one, or the cheap one, which
    /// finds and makes rules whatever was chosen.
    fn ai_lacks(&self, has: Option<&[Grade]>) -> Option<Grade> {
        let has = has?;
        let wanted = [self.ai.settings.grade, Grade::Cheap];
        wanted.into_iter().find(|grade| !has.contains(grade))
    }

    /// What is said about the key is that all is well with it.
    pub fn ai_note_is_good(&self) -> bool {
        let note = self.ai_draft().and_then(|draft| draft.note.as_ref());
        matches!(note, Some((_, Note::Checked { has, answers: Ok(()) }))
            if self.ai_lacks(has.as_deref()).is_none())
    }

    /// The folder that 지금 폴더 추가 would put among those never sent. `None`: what the active pane shows is no
    /// folder, or is among them.
    pub fn ai_folder_to_add(&self) -> Option<VPath> {
        let folder = self.tab(self.active).location();
        let is_new = match &self.ai.settings.never {
            NeverList::Known(folders) => {
                self.ai.settings.on
                    && !folders
                        .iter()
                        .any(|known| VPath::parse(known).is_ok_and(|known| known == *folder))
            }
            NeverList::Unread(_) => true,
        };
        (is_new && never::names_a_folder(&folder.to_uri())).then(|| folder.clone())
    }

    /// 지금 폴더 추가. A list that could not be read is made anew with it, and AI can be switched on again.
    pub fn ai_folder_added(&mut self) -> Vec<Effect> {
        let Some(folder) = self.ai_folder_to_add() else {
            return Vec::new();
        };
        match &mut self.ai.settings.never {
            NeverList::Known(folders) => folders.push(folder.to_uri()),
            never @ NeverList::Unread(_) => *never = NeverList::Known(vec![folder.to_uri()]),
        }
        self.ai_changed()
    }

    /// 빼기 of the folder `at`.
    pub fn ai_folder_removed(&mut self, at: usize) -> Vec<Effect> {
        match &mut self.ai.settings.never {
            NeverList::Known(folders) if self.ai.settings.on && at < folders.len() => {
                folders.remove(at);
            }
            _ => return Vec::new(),
        }
        self.ai_changed()
    }

    /// Opens a page of the chosen service in the browser.
    pub fn ai_browse(&self, page: Page) -> Vec<Effect> {
        let settings = &self.ai.settings;
        if !settings.on {
            return Vec::new();
        }
        vec![Effect::Ai(AiTask::Browse(settings.service, page))]
    }

    /// The button `at` of the line about the key.
    pub fn ai_note_pressed(&mut self, at: usize) -> Vec<Effect> {
        let line = self.ai_note();
        match line.and_then(|line| line.buttons.get(at).copied()) {
            Some(TroubleButton::GoOn) => self.ai_check(true),
            Some(TroubleButton::Page(page)) => self.ai_browse(page),
            // The window that they lead to is this one, and a check has no other model.
            Some(TroubleButton::Settings | TroubleButton::UseModel { .. }) | None => Vec::new(),
        }
    }
}

/// What there is to say of a key that was given: nothing when it is where it was to be.
fn given_text(given: Given, other: Option<Service>) -> String {
    let mut lines = Vec::new();
    if given.kept == Kept::NotStored {
        lines.push(words::ai_key_not_stored().to_owned());
    }
    if given.old_stays {
        lines.push(words::ai_key_not_forgotten().to_owned());
    }
    if given.kept != Kept::Nowhere {
        lines.extend(other.map(words::ai_key_other));
    }
    lines.join("\n")
}
