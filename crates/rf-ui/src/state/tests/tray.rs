//! The jobs going on behind the tray icon while the window is hidden (XFER-15): where the
//! question before the window closes offers it, the icon's menu, the window coming back to
//! ask, and the app's end after the last job, in the order the app always ends.

use std::time::Duration;

use super::jobs::finish;
use super::*;
use crate::dialogs::{ConfirmPurpose, Modal};
use crate::jobs::Started;
use crate::notify::Notice;
use crate::resolver::{Asked, Question};
use crate::settings::{OpenIn, WinEOpens};
use crate::words::{self, JobWork};
use rf_ipc::{OpenRequest, OpenTarget, Source};
use rf_jobs::{
    DeleteMethod, DeleteSpec, ErrorPolicy, FailureReason, ItemFailure, JobEvent, JobSpec, JobState,
    Stage,
};

fn trash(names: &[&str]) -> JobSpec {
    JobSpec::Delete(DeleteSpec {
        paths: names
            .iter()
            .map(|name| folder("a").join(name).expect("a name"))
            .collect(),
        method: DeleteMethod::Trash,
        errors: ErrorPolicy::Continue,
        retried: false,
    })
}

/// Follows the trash of `name` as job `id`, which a worker runs now.
fn running(state: &mut AppState, id: u64, name: &str) {
    state.track(Started {
        id: JobId(id),
        spec: Some(Arc::new(trash(&[name]))),
        work: JobWork::Trash,
        origin: None,
        via_history: false,
    });
    set_state(state, id, JobState::Running);
}

fn set_state(state: &mut AppState, id: u64, job: JobState) {
    state.job_event(JobEvent::State {
        id: JobId(id),
        state: job,
    });
}

/// A state with the tray where the system has one, and jobs `ids` running.
fn with_jobs(ids: &[u64]) -> AppState {
    let mut state = ready(vec![], vec![]);
    state.set_tray(true);
    for &id in ids {
        running(&mut state, id, &format!("x{id}"));
    }
    state
}

/// Closes the window and goes on behind the tray icon.
fn to_tray(state: &mut AppState) {
    assert_eq!(state.request_close(), []);
    assert_eq!(state.confirm_alternative(), [Effect::ToTray]);
    assert!(state.background());
}

fn the_confirm(state: &AppState) -> &crate::dialogs::Confirm {
    match state.modal() {
        Some(Modal::Confirm(confirm)) => confirm,
        other => panic!("a confirmation, not {other:?}"),
    }
}

fn question(id: u64, job: u64) -> Question {
    Question {
        id,
        job: JobId(job),
        asked: Asked::Preflight(Vec::new()),
    }
}

#[test]
fn closing_with_jobs_offers_the_tray_where_the_system_has_one() {
    // Without a tray the question is as it was.
    let mut state = with_jobs(&[1]);
    state.set_tray(false);
    state.request_close();
    let confirm = the_confirm(&state);
    assert_eq!((confirm.question.as_str(), confirm.alt.as_str()), ("", ""));
    assert_eq!(state.confirm_alternative(), []);
    state.dialog_cancelled();

    // With one, it asks whether the jobs go on behind it, its main answer.
    state.set_tray(true);
    state.request_close();
    let confirm = the_confirm(&state);
    assert_eq!(confirm.purpose, ConfirmPurpose::Quit);
    assert_eq!(confirm.question, words::quit_or_tray(Os::CURRENT));
    assert_eq!(confirm.alt, words::continue_in_tray(Os::CURRENT));
    assert_eq!(confirm.ok, "끝내기");
    assert_eq!(state.confirm_alternative(), [Effect::ToTray]);
    assert!(state.background());
    assert_eq!(state.modal(), None);
    assert!(!state.quitting());
    // The icon shows how far the job has got, and the app.
    let view = state.tray_view("앱").expect("behind the tray");
    assert!(
        view.status.starts_with("앱\n휴지통으로 보내는 중 0%"),
        "{view:?}"
    );
    assert_eq!(view.label, "0%");
    assert!(!view.all_paused);
}

#[test]
fn the_tray_is_not_offered_while_a_question_waits() {
    let mut state = with_jobs(&[1]);
    state.question(question(7, 1));
    state.request_close();
    // The question waits under the confirmation: going behind the tray would leave it there.
    assert_eq!(the_confirm(&state).alt, "");
    assert_eq!(state.confirm_alternative(), []);
    assert!(!state.background());
}

#[test]
fn behind_the_tray_a_question_brings_the_window_back() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    assert_eq!(state.question(question(7, 1)), [Effect::FromTray]);
    assert!(!state.background());
    assert!(matches!(state.modal(), Some(Modal::Preflight(q)) if q.id == 7));
    assert_eq!(state.tray_view("앱"), None);
}

#[test]
fn the_tray_menu_pauses_resumes_opens_and_quits() {
    let mut state = with_jobs(&[1, 2]);
    // Nothing behind the tray: its menu does nothing.
    assert_eq!(state.tray_command(TrayCommand::PauseAll), []);
    to_tray(&mut state);
    assert_eq!(
        state.tray_command(TrayCommand::PauseAll),
        [
            Effect::Job(JobEffect::Pause(JobId(1))),
            Effect::Job(JobEffect::Pause(JobId(2)))
        ]
    );
    set_state(&mut state, 1, JobState::Paused);
    assert!(!state.tray_view("앱").expect("shows").all_paused);
    set_state(&mut state, 2, JobState::Paused);
    assert!(state.tray_view("앱").expect("shows").all_paused);
    assert_eq!(
        state.tray_command(TrayCommand::ResumeAll),
        [
            Effect::Job(JobEffect::Resume(JobId(1))),
            Effect::Job(JobEffect::Resume(JobId(2)))
        ]
    );
    set_state(&mut state, 1, JobState::Running);
    set_state(&mut state, 2, JobState::Running);
    // 창 열기: the window comes back, and the icon goes.
    assert_eq!(state.tray_command(TrayCommand::Open), [Effect::FromTray]);
    assert!(!state.background());
    assert_eq!(state.tray_view("앱"), None);
    // 끝내기 while jobs run: the window comes back with the question before the app ends,
    // without the tray this time; yes ends the app as ever.
    to_tray(&mut state);
    assert_eq!(state.tray_command(TrayCommand::Quit), [Effect::FromTray]);
    let confirm = the_confirm(&state);
    assert_eq!(confirm.purpose, ConfirmPurpose::Quit);
    assert_eq!(confirm.alt, "");
    assert_eq!(state.confirm_accepted(), [Effect::Quit]);
    assert!(state.quitting());
}

/// 탐색기 열기 opens home in the system's own file manager and leaves the window hidden; without a
/// home folder, and once the app ends, nothing happens.
#[test]
fn the_tray_menu_opens_home_in_the_system_s_file_manager() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    state.home = Some(folder("home"));
    assert_eq!(
        state.tray_command(TrayCommand::SystemFiles),
        [Effect::Shell(ShellWork::SystemFiles(folder("home")))]
    );
    assert!(state.background());
    state.home = None;
    assert_eq!(state.tray_command(TrayCommand::SystemFiles), []);
    state.home = Some(folder("home"));
    state.quitting = true;
    assert_eq!(state.tray_command(TrayCommand::SystemFiles), []);
}

#[test]
fn the_last_job_behind_the_tray_is_told_of_and_the_app_ends() {
    let mut state = with_jobs(&[1, 2]);
    to_tray(&mut state);
    // The first one ends quickly: nothing to tell yet, and the jobs go on.
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |report| {
        report.elapsed = Duration::from_secs(2);
    });
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Notify(_) | Effect::Quit))
    );
    assert!(state.background());
    // The last one ends: one notification, whatever time it took, then the app's end, which
    // writes the settings, shuts the engine down and then releases the questions (`Quit`).
    let effects = finish(&mut state, 2, &trash(&["x2"]), JobWork::Trash, |report| {
        report.elapsed = Duration::from_secs(1);
    });
    let at = |wanted: fn(&Effect) -> bool| effects.iter().position(wanted);
    let notified = at(|effect| matches!(effect, Effect::Notify(_))).expect("told");
    let quit = at(|effect| *effect == Effect::Quit).expect("the end");
    assert!(notified < quit, "{effects:?}");
    assert_eq!(
        effects[notified],
        Effect::Notify(Notice {
            title: "휴지통으로 보내기를 마쳤습니다 · 항목 1개".to_owned(),
            body: format!("x2\n{}", words::all_jobs_done()),
        })
    );
    assert!(state.quitting());
    assert_eq!(state.tray_view("앱"), None);
}

#[test]
fn a_job_end_that_asks_brings_the_window_back_instead_of_ending() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    // The trash refused an item: the app asks before deleting it for good.
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |report| {
        report.failures.push(ItemFailure {
            source: Some(folder("a").join("x1").expect("a name")),
            target: None,
            stage: Stage::Delete,
            kind: ErrorKind::Unsupported,
            message: String::new(),
            reason: Some(FailureReason::TrashRefused),
        });
    });
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(!effects.contains(&Effect::Quit));
    assert!(!state.background() && !state.quitting());
    assert!(matches!(
        state.modal(),
        Some(Modal::Confirm(confirm)) if matches!(confirm.purpose, ConfirmPurpose::DeletePermanently(_))
    ));
}

#[test]
fn jobs_that_end_before_the_answer_end_the_app_at_once() {
    let mut state = with_jobs(&[1]);
    state.request_close();
    finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |_| {});
    // Nothing is left to go on behind the tray.
    assert_eq!(state.confirm_alternative(), [Effect::Quit]);
    assert!(state.quitting() && !state.background());
}

#[test]
fn every_job_paused_offers_no_tray() {
    let mut state = with_jobs(&[1, 2]);
    set_state(&mut state, 1, JobState::Paused);
    set_state(&mut state, 2, JobState::Paused);
    // Nothing behind the tray would end them: the plain question.
    state.request_close();
    assert_eq!(the_confirm(&state).alt, "");
    assert_eq!(state.confirm_alternative(), []);
    state.dialog_cancelled();
    // One going on again: the tray is offered.
    set_state(&mut state, 2, JobState::Running);
    state.request_close();
    assert_ne!(the_confirm(&state).alt, "");
}

#[test]
fn only_paused_jobs_left_bring_the_window_back() {
    let mut state = with_jobs(&[1, 2]);
    to_tray(&mut state);
    set_state(&mut state, 2, JobState::Paused);
    // The running one ends; the paused one would never end behind the tray.
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |_| {});
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(!effects.contains(&Effect::Quit));
    assert!(!state.background() && !state.quitting());
    assert_eq!(state.active_jobs(), 1);
}

#[test]
fn whatever_asks_the_user_brings_a_hidden_window_back() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    assert_eq!(state.follow_background(), []);
    // A confirmation, however it came, is never left behind the hidden window.
    state.open(Modal::Confirm(crate::dialogs::Confirm::quit(1, None)));
    assert_eq!(state.follow_background(), [Effect::FromTray]);
    assert!(!state.background());
    assert_eq!(state.follow_background(), []);
}

#[test]
fn a_job_that_failed_out_of_sight_brings_the_window_back_at_the_end() {
    let mut state = with_jobs(&[1, 2]);
    to_tray(&mut state);
    // One fails while the other goes on: the jobs go on hidden.
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |report| {
        report.outcome = rf_jobs::Outcome::CompletedWithErrors;
        report.failures.push(ItemFailure {
            source: Some(folder("a").join("x1").expect("a name")),
            target: None,
            stage: Stage::Delete,
            kind: ErrorKind::PermissionDenied,
            message: String::new(),
            reason: None,
        });
    });
    assert!(!effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(state.background());
    // The last one ends well: the notification says the window came back to show what failed,
    // and the app goes on, with 최근 완료 and its 자세히.
    let effects = finish(&mut state, 2, &trash(&["x2"]), JobWork::Trash, |_| {});
    let notified = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Notify(notice) => Some(notice.body.clone()),
            _ => None,
        })
        .expect("told");
    assert_eq!(
        notified,
        format!("x2\n{}", words::all_jobs_done_with_failures())
    );
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(!effects.contains(&Effect::Quit));
    assert!(!state.quitting() && !state.background());
    assert!(state.recent_rows().iter().any(|row| row.details));
}

#[test]
fn a_second_start_shows_the_window() {
    let mut state = with_jobs(&[1]);
    // In front already: it comes forward all the same.
    assert_eq!(state.show_asked(), [Effect::FromTray]);
    to_tray(&mut state);
    assert_eq!(state.show_asked(), [Effect::FromTray]);
    assert!(!state.background());
    assert_eq!(state.tray_view("앱"), None);
}

/// 밖에서 연 폴더 = 새 창 while the window is behind the tray icon (WINX-05): the window comes
/// back before the new one opens, so the end of the last job, which the user now sees, does not
/// end the app under the new window.
#[test]
fn a_request_for_a_new_window_from_behind_the_tray_keeps_the_app_after_the_last_job() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    state.set_open_in(OpenIn::Window);
    let request = OpenRequest {
        target: OpenTarget::Home,
        select: Vec::new(),
        source: Source::Start,
    };
    assert_eq!(
        state.open_asked(request, WinEOpens::Home),
        [
            Effect::FromTray,
            Effect::OpenWindow {
                folder: folder("home"),
                select: Vec::new(),
            }
        ]
    );
    assert!(!state.background());
    assert_eq!(state.tray_view("앱"), None);

    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |_| {});
    assert!(!effects.contains(&Effect::Quit), "{effects:?}");
    assert!(!state.quitting());
}

#[test]
fn the_clean_removal_has_the_app_end_as_the_close_button_does() {
    // No job runs: it ends at once, without a question, and only once.
    let mut idle = ready(vec![], vec![]);
    assert_eq!(idle.quit_asked(true), [Effect::Quit]);
    assert!(idle.quitting());
    assert_eq!(idle.quit_asked(true), []);

    // Jobs run, and the window is behind the tray icon: it comes back with the usual question,
    // and nothing ends until it is answered.
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    assert_eq!(state.quit_asked(true), [Effect::FromTray]);
    assert!(!state.background() && !state.quitting());
    assert_eq!(the_confirm(&state).purpose, ConfirmPurpose::Quit);
    assert_eq!(state.confirm_accepted(), [Effect::Quit]);
    assert!(state.quitting());
}

/// 끝내기 with other windows open (LAY-07): the question while jobs run offers no tray, which
/// only the last window hides behind; the last window's offers it as its close button does.
#[test]
fn the_app_s_end_offers_the_tray_only_to_the_last_window() {
    let mut beside = with_jobs(&[1]);
    assert_eq!(beside.quit_asked(false), [Effect::FromTray]);
    let asked = the_confirm(&beside);
    assert_eq!(
        (&asked.purpose, asked.alt.as_str()),
        (&ConfirmPurpose::Quit, "")
    );
    assert!(!beside.quitting());

    let mut alone = with_jobs(&[1]);
    assert_eq!(alone.quit_asked(true), [Effect::FromTray]);
    assert_ne!(the_confirm(&alone).alt, "");
    let mut closed = with_jobs(&[1]);
    assert_eq!(closed.request_close(), []);
    assert_eq!(the_confirm(&closed).alt, the_confirm(&alone).alt);
}

#[test]
fn a_tray_icon_that_could_not_be_made_leaves_the_window_and_the_offer_goes() {
    let mut state = with_jobs(&[1]);
    to_tray(&mut state);
    let effects = state.tray_unavailable();
    assert_eq!(
        effects,
        [Effect::Notice(words::tray_unavailable().to_owned())]
    );
    assert!(!state.background());
    // From now on the question is the plain one.
    state.request_close();
    assert_eq!(the_confirm(&state).alt, "");
}

/// Follows the rename of `name` as job `id`, queued: renames go in the lane of their own, which
/// a paused copy or trash does not hold.
fn rename_queued(state: &mut AppState, id: u64, name: &str) {
    state.track(Started {
        id: JobId(id),
        spec: Some(Arc::new(JobSpec::Rename {
            from: folder("a").join(name).expect("a name"),
            to: folder("a").join(format!("{name}2")).expect("a name"),
        })),
        work: JobWork::Rename,
        origin: None,
        via_history: false,
    });
    set_state(state, id, JobState::Queued);
}

/// Follows the trash of `name` as job `id`, queued: in the lane of the long jobs.
fn trash_queued(state: &mut AppState, id: u64, name: &str) {
    state.track(Started {
        id: JobId(id),
        spec: Some(Arc::new(trash(&[name]))),
        work: JobWork::Trash,
        origin: None,
        via_history: false,
    });
    set_state(state, id, JobState::Queued);
}

#[test]
fn a_job_queued_behind_a_paused_one_in_its_lane_does_not_go_on() {
    // The trash under way is paused; another one waits behind it in the same lane.
    let mut state = with_jobs(&[1]);
    set_state(&mut state, 1, JobState::Paused);
    trash_queued(&mut state, 2, "x2");
    state.request_close();
    assert_eq!(
        the_confirm(&state).alt,
        "",
        "nothing behind the tray would end"
    );
    state.dialog_cancelled();
    // A rename queued in its own lane goes on.
    rename_queued(&mut state, 3, "x3");
    state.request_close();
    assert_ne!(the_confirm(&state).alt, "");
    state.dialog_cancelled();
    // A paused trash still queued holds nothing: its lane passes over it.
    let mut state = with_jobs(&[]);
    trash_queued(&mut state, 4, "x4");
    set_state(&mut state, 4, JobState::Paused);
    trash_queued(&mut state, 5, "x5");
    state.request_close();
    assert_ne!(the_confirm(&state).alt, "");
}

#[test]
fn behind_the_tray_a_job_left_behind_a_paused_one_brings_the_window_back() {
    let mut state = with_jobs(&[1]);
    trash_queued(&mut state, 2, "x2");
    // A rename runs alongside.
    rename_queued(&mut state, 3, "x3");
    set_state(&mut state, 3, JobState::Running);
    to_tray(&mut state);
    set_state(&mut state, 1, JobState::Paused);
    // The rename ends; the trash queued behind the paused one would never start.
    let rename = JobSpec::Rename {
        from: folder("a").join("x3").expect("a name"),
        to: folder("a").join("x32").expect("a name"),
    };
    let effects = finish(&mut state, 3, &rename, JobWork::Rename, |_| {});
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(!state.background() && !state.quitting());
}

#[test]
fn a_look_at_copies_under_way_offers_no_tray() {
    use super::copies::{copy_of, in_b, undo_refused};
    let mut state = with_jobs(&[1]);
    // An undo of a copy could not trash the copy: a worker looks at its original, which may
    // end in a question.
    let (spec, record) = copy_of(&["a.txt"]);
    finish(&mut state, 5, &spec, JobWork::Copy, |report| {
        report.undo = Some(record.clone());
    });
    undo_refused(&mut state, 6, &record, &[in_b("a.txt")]);
    assert!(state.checking_copies());
    // Going behind the tray would bring the window straight back: the plain question.
    state.request_close();
    assert_eq!(the_confirm(&state).alt, "");
    assert_eq!(state.confirm_alternative(), []);
    assert!(!state.background());
}

// The resident app (WINX-04).

/// A resident app's state with jobs `ids` running.
fn resident(ids: &[u64]) -> AppState {
    let mut state = with_jobs(ids);
    state.set_resident(true);
    state
}

/// The folders `effects` list again as the window shows, one for each tab, and the rest of
/// `effects`.
fn woken(effects: Vec<Effect>) -> (Vec<VPath>, Vec<Effect>) {
    let mut folders = Vec::new();
    let mut rest = Vec::new();
    for effect in effects {
        match effect {
            Effect::Load(request) => folders.push(request.path),
            other => rest.push(other),
        }
    }
    (folders, rest)
}

/// A folder that is watched is in use: a window that only waits behind the icon, for days
/// perhaps, holds none, and shows them again as they are by then.
#[test]
fn the_folders_of_a_resident_window_rest_while_it_is_hidden() {
    let mut state = resident(&[]);
    state.panes[LEFT].add_tab(folder("c"));
    let watched: Vec<u64> = state
        .panes
        .iter()
        .flat_map(Pane::tabs)
        .map(Tab::generation)
        .collect();
    assert_eq!(watched.len(), 3);
    assert!(watched.iter().all(|tab| state.generations().contains(tab)));
    state.request_close();
    assert!(state.folders_rest());
    assert!(!watched.iter().any(|tab| state.generations().contains(tab)));

    let (folders, rest) = woken(state.show_asked());
    assert_eq!(rest, [Effect::FromTray]);
    assert_eq!(folders, [folder("a"), folder("c"), folder("b")]);
    assert!(!state.folders_rest());
    // A folder that went meanwhile is left for the nearest one above it, as when it is watched.
    let gone = state.panes[RIGHT].active_tab().generation();
    let effects = state.loaded(LoadEvent::Failed {
        generation: gone,
        kind: ErrorKind::NotFound,
    });
    assert_eq!(
        effects,
        [Effect::FindExisting {
            generation: gone,
            path: folder("b")
        }]
    );
    // A window that shows already lists nothing again.
    assert_eq!(state.show_asked(), [Effect::FromTray]);

    // An app that hides only while its jobs run keeps its watches.
    let mut state = with_jobs(&[1]);
    state.request_close();
    assert_eq!(state.confirm_alternative(), [Effect::ToTray]);
    assert!(!state.folders_rest());
}

#[test]
fn a_hidden_window_whose_mode_goes_off_waits_for_its_jobs_alone() {
    // Nothing is under way: the app ends, as at the close button of one that is not resident.
    let mut state = resident(&[]);
    state.request_close();
    assert_eq!(state.resident_changed(false), [Effect::Quit]);
    // A job goes on, and its end is the app's.
    let mut state = resident(&[1]);
    state.request_close();
    assert_eq!(state.resident_changed(false), []);
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |_| {});
    assert!(effects.contains(&Effect::Quit), "{effects:?}");
    // A paused one would wait for ever.
    let mut state = resident(&[1]);
    set_state(&mut state, 1, JobState::Paused);
    state.request_close();
    let (_, rest) = woken(state.resident_changed(false));
    assert_eq!(rest, [Effect::FromTray]);
    // A window that shows only learns of it.
    let mut state = resident(&[]);
    assert_eq!(state.resident_changed(false), []);
    assert_eq!(state.resident_changed(true), []);
    assert!(state.resident() && !state.quitting());
}

fn asks_for(target: OpenTarget) -> OpenRequest {
    OpenRequest {
        target,
        select: Vec::new(),
        source: Source::Start,
    }
}

#[test]
fn a_resident_app_hides_its_last_window_and_opens_requests_in_it() {
    let mut state = resident(&[]);
    // No question, and not the end: the window waits behind the icon.
    assert_eq!(state.request_close(), [Effect::ToTray]);
    assert!(state.background() && !state.quitting());
    // The close button of a window that is hidden already (the installer's) changes nothing.
    assert_eq!(state.request_close(), []);
    // A folder opened elsewhere shows in the hidden window, even where a new window is asked
    // for: the hidden one is it.
    state.set_open_in(OpenIn::Window);
    let tabs = state.panes[state.active].tabs().len();
    let effects = state.open_asked(asks_for(OpenTarget::Home), WinEOpens::Home);
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenWindow { .. })),
        "{effects:?}"
    );
    assert_eq!(state.panes[state.active].tabs().len(), tabs + 1);
    assert_eq!(state.tab(state.active).location(), &folder("home"));
    assert!(!state.background());
    // With the window there, the setting is as it was.
    let effects = state.open_asked(asks_for(OpenTarget::Home), WinEOpens::Home);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenWindow { .. })),
        "{effects:?}"
    );

    // Without a tray there is nowhere to wait: the app ends as ever.
    let mut state = resident(&[]);
    state.set_tray(false);
    assert!(!state.resident());
    assert_eq!(state.request_close(), [Effect::Quit]);
}

#[test]
fn a_resident_app_hides_while_jobs_run_and_stays_when_they_end() {
    let mut state = resident(&[1, 2]);
    assert_eq!(state.request_close(), [Effect::ToTray]);
    let view = state.tray_view("앱").expect("behind the icon");
    assert!(view.jobs && view.status.starts_with("앱\n"), "{view:?}");
    // A paused job waits behind the icon, whose menu goes on with it.
    set_state(&mut state, 2, JobState::Paused);
    let effects = finish(&mut state, 1, &trash(&["x1"]), JobWork::Trash, |_| {});
    assert!(!effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(state.background());
    // The last one ends: the app stays, and only a job that took long is told of.
    let effects = finish(&mut state, 2, &trash(&["x2"]), JobWork::Trash, |report| {
        report.elapsed = Duration::from_secs(11);
    });
    assert!(!effects.contains(&Effect::Quit), "{effects:?}");
    assert!(!effects.contains(&Effect::FromTray), "{effects:?}");
    let told: Vec<&Notice> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Notify(notice) => Some(notice),
            _ => None,
        })
        .collect();
    assert_eq!(told.len(), 1, "{effects:?}");
    assert!(!told[0].body.contains(words::all_jobs_done()), "{told:?}");
    assert!(state.background() && !state.quitting());
    let view = state.tray_view("앱").expect("behind the icon");
    assert_eq!((view.status.as_str(), view.jobs), ("앱", false));

    // One that ended quickly is not told of.
    running(&mut state, 3, "x3");
    let effects = finish(&mut state, 3, &trash(&["x3"]), JobWork::Trash, |report| {
        report.elapsed = Duration::from_secs(1);
    });
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Notify(_) | Effect::Quit | Effect::FromTray)),
        "{effects:?}"
    );

    // One that left items it could not process brings the window back.
    running(&mut state, 4, "x4");
    let effects = finish(&mut state, 4, &trash(&["x4"]), JobWork::Trash, |report| {
        report.outcome = rf_jobs::Outcome::CompletedWithErrors;
        report.failures.push(ItemFailure {
            source: Some(folder("a").join("x4").expect("a name")),
            target: None,
            stage: Stage::Delete,
            kind: ErrorKind::PermissionDenied,
            message: String::new(),
            reason: None,
        });
    });
    assert!(effects.contains(&Effect::FromTray), "{effects:?}");
    assert!(!state.background() && !state.quitting());
}

#[test]
fn a_question_of_a_job_keeps_a_resident_window() {
    let mut state = resident(&[1]);
    state.question(question(7, 1));
    // Hidden, it would stay unanswered: the question before the end, without the tray.
    assert_eq!(state.request_close(), []);
    let confirm = the_confirm(&state);
    assert_eq!(confirm.purpose, ConfirmPurpose::Quit);
    assert_eq!(confirm.alt, "");
    assert!(!state.background());
    // Behind the icon, a question brings the window back.
    let mut state = resident(&[1]);
    state.request_close();
    let (_, rest) = woken(state.question(question(7, 1)));
    assert_eq!(rest, [Effect::FromTray]);
    assert!(!state.background());
}

#[test]
fn what_shows_over_a_resident_window_closes_with_it_but_the_offer_of_the_last_run_s_jobs() {
    let mut state = resident(&[]);
    state.open(Modal::Confirm(crate::dialogs::Confirm::quit(1, None)));
    let left = Modal::Recovery(crate::dialogs::Recovery { jobs: Vec::new() });
    state.open(left.clone());
    assert_eq!(state.request_close(), [Effect::ToTray]);
    assert_eq!(state.modal(), None);
    // It does not bring the window straight back, and shows with it later.
    assert_eq!(state.follow_background(), []);
    assert_eq!(woken(state.show_asked()).1, [Effect::FromTray]);
    assert_eq!(state.modal(), Some(&left));
}

#[test]
fn a_resident_app_shows_its_icon_with_its_window() {
    let mut state = resident(&[1]);
    // The window shows, and its job panel tells how far the job is: the icon names the app.
    let view = state.tray_view("앱").expect("the icon");
    assert_eq!(
        (view.status.as_str(), view.label.as_str(), view.jobs),
        ("앱", "", false)
    );
    // Its menu works all the same: 창 열기 brings the window to the front.
    assert_eq!(state.tray_command(TrayCommand::Open), [Effect::FromTray]);
    // Not resident any more: the icon goes.
    state.set_resident(false);
    assert_eq!(state.tray_view("앱"), None);
    assert_eq!(state.tray_command(TrayCommand::Open), []);
}

#[test]
fn quitting_a_resident_app_ends_it() {
    for hidden in [false, true] {
        let mut state = resident(&[]);
        if hidden {
            state.request_close();
        }
        assert_eq!(state.tray_command(TrayCommand::Quit), [Effect::Quit]);
        assert!(state.quitting());
        assert_eq!(state.tray_view("앱"), None);
    }
    let mut state = resident(&[]);
    assert_eq!(state.quit_asked(true), [Effect::Quit]);
    // While jobs run it asks, without the tray: the close button is the way there.
    let mut state = resident(&[1]);
    assert_eq!(state.quit_asked(true), [Effect::FromTray]);
    let confirm = the_confirm(&state);
    assert_eq!(confirm.purpose, ConfirmPurpose::Quit);
    assert_eq!((confirm.question.as_str(), confirm.alt.as_str()), ("", ""));
    // The window's close button over that question hides it, and the job goes on.
    assert_eq!(state.request_close(), [Effect::ToTray]);
    assert_eq!(state.modal(), None);
    assert!(state.background());
}

#[test]
fn a_start_at_sign_in_shows_no_window() {
    let mut state = resident(&[]);
    assert_eq!(state.start_hidden(), [Effect::ToTray]);
    assert!(state.background());
    // The icon could not be made: the window shows, with why.
    let (folders, rest) = woken(state.tray_unavailable());
    assert_eq!(folders.len(), 2);
    assert_eq!(
        rest,
        [
            Effect::FromTray,
            Effect::Notice(words::tray_unavailable().to_owned())
        ]
    );
    assert!(!state.background());

    // Something waits for the user already, or the app is not resident: the window shows.
    let mut state = resident(&[]);
    state.open(Modal::Recovery(crate::dialogs::Recovery {
        jobs: Vec::new(),
    }));
    assert_eq!(state.start_hidden(), [Effect::FromTray]);
    let mut state = with_jobs(&[]);
    assert_eq!(state.start_hidden(), [Effect::FromTray]);
    assert!(!state.background());
}
