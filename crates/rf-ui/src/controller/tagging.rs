//! The two windows about labels and tags: 태그 달기 (META-02) and 라벨 이름 바꾸기 (META-01). What they do is
//! [`AppState`]'s (`state::tag_form`).

use super::with;
use crate::dialogs::Modal;
use crate::state::{AppState, TagKey};
use crate::stickers::Label;
use crate::windows::WindowId;
use crate::{MainWindow, TagAct, ui_bridge};

/// Gives `window` what the one of the two that `modal` is shows, numbered `serial` (a new number starts its
/// keys again).
pub(super) fn show(window: &MainWindow, modal: Option<&Modal>, serial: i32) {
    match modal {
        Some(Modal::Tags(form)) => window.set_tags_view(ui_bridge::tags_view(form, serial)),
        Some(Modal::LabelNames(names)) => {
            window.set_label_names_view(ui_bridge::label_names_view(names, serial));
        }
        _ => {}
    }
}

/// Whether `shown` and `now` are the same one of the two, in which something was typed or chosen.
pub(super) fn both(shown: &Modal, now: &Modal) -> bool {
    matches!(
        (shown, now),
        (Modal::Tags(_), Modal::Tags(_)) | (Modal::LabelNames(_), Modal::LabelNames(_))
    )
}

/// The callbacks of the two windows: what is typed, the keys and the clicks, and their buttons.
pub(super) fn connect(window: &MainWindow, id: WindowId) {
    window.on_tags_edited(move |text| {
        with(id, |c| {
            c.update(|state| {
                state.tags_edited(&text);
                Vec::new()
            });
        });
    });
    window.on_tags_act(move |what, index| {
        let at = usize::try_from(index).unwrap_or(0);
        let key = match what {
            TagAct::Add => TagKey::Add,
            TagAct::Back => TagKey::Back,
            TagAct::Up => TagKey::Up,
            TagAct::Down => TagKey::Down,
            TagAct::Toggle => TagKey::Toggle(at),
            TagAct::Offer => TagKey::Offer(at),
        };
        with(id, |c| c.update(|state| state.tag_key(key)));
    });
    window.on_tags_accepted(move || {
        with(id, |c| c.update(AppState::tags_confirmed));
    });
    window.on_label_name_edited(move |label, text| {
        let label = usize::try_from(label).ok();
        if let Some(label) = label.and_then(|at| Label::ALL.get(at)) {
            with(id, |c| {
                c.update(|state| {
                    state.label_name_edited(*label, &text);
                    Vec::new()
                });
            });
        }
    });
    window.on_label_names_accepted(move || {
        with(id, |c| c.update(AppState::label_names_confirmed));
    });
}

#[cfg(test)]
mod tests;
