//! 바꾸기 ▸ (CONV): the menu's items, and the window that asks for pages or a password, which leaves the
//! screen's view with it.

use slint::Model as _;

use super::{Controller, post, spawn_worker, with};
use crate::convert::{ConvertField, ConvertOffer};
use crate::state::AppState;
use crate::windows::WindowId;
use crate::{ConvertView, MainWindow};

/// The callbacks of the window that asks what a way of 바꾸기 needs: the text of a field, 암호 표시 and its
/// button.
pub(super) fn connect(window: &MainWindow, id: WindowId) {
    window.on_convert_edited(move |field, text| {
        let field = usize::try_from(field).ok();
        if let Some(field) = field.and_then(|at| ConvertField::ALL.get(at)) {
            with(id, |c| {
                c.update(|state| {
                    state.convert_edited(*field, &text);
                    Vec::new()
                });
            });
        }
    });
    window.on_convert_shown(move |on| {
        with(id, |c| {
            c.update(|state| {
                state.convert_shown(on);
                Vec::new()
            });
        });
    });
    window.on_convert_accepted(move || {
        with(id, |c| c.update(AppState::convert_confirmed));
    });
}

/// The window closed: its texts do not stay in the screen's view. It keeps its number, whose change would
/// give the closing window the keys.
pub(super) fn forget_texts(window: &MainWindow) {
    let shown = window.get_convert_view();
    if shown.texts.row_count() > 0 {
        window.set_convert_view(ConvertView {
            serial: shown.serial,
            ..ConvertView::default()
        });
    }
}

/// Looks for a program on this computer that converts sounds and videos, and tells the windows `ids`
/// whether there is one. Blocks; call it on a worker thread.
pub(super) fn tell_media(ids: &[WindowId]) {
    let there = rf_convert::converts_media();
    for id in ids {
        post(*id, move |c| c.converts_media.set(there));
    }
}

impl Controller {
    /// What 바꾸기 ▸ of pane `side` offers; `None` when it is not there. When it only says that there is no
    /// program for sounds and videos, one is looked for again: it may have been installed since, and the
    /// next menu knows, whichever window it is in.
    pub(super) fn convert_offer(&self, side: usize) -> Option<ConvertOffer> {
        self.offer_from(|state, media| state.convert_offer(side, media))
    }

    /// What the menu under the toolbar's button offers, in the same way.
    pub(super) fn convert_menu_offer(&self) -> Option<ConvertOffer> {
        self.offer_from(AppState::convert_menu_offer)
    }

    fn offer_from(
        &self,
        ask: impl FnOnce(&AppState, bool) -> Option<ConvertOffer>,
    ) -> Option<ConvertOffer> {
        let media = self.converts_media.get();
        let offer = ask(self.state.borrow().as_ref()?, media)?;
        if offer.ways.is_empty() {
            let ids = crate::windows::in_order();
            spawn_worker(self.id, "rf-ui-media", move || tell_media(&ids));
        }
        Some(offer)
    }

    /// The item `name` of the menu under the toolbar's button was chosen.
    pub(super) fn convert_menu_chosen(&self, name: &str) {
        let media = self.converts_media.get();
        self.update(|state| state.convert_menu_chosen(name, media));
    }

    /// That menu closed with nothing chosen.
    pub(super) fn convert_menu_closed(&self) {
        self.update(|state| {
            state.convert_menu_closed();
            Vec::new()
        });
    }

    /// The toolbar's button (`convert`), and the items of 바꾸기 ▸: true when `name` was one of them.
    pub(super) fn convert_command(&self, name: &str) -> bool {
        if name == "convert" {
            self.update(AppState::convert_pressed);
            return true;
        }
        let is_one = name.starts_with("convert:");
        if is_one {
            let media = self.converts_media.get();
            self.update(|state| state.convert_chosen(name, media));
        }
        is_one
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rf_core::{Entry, EntryKind};
    use slint::ComponentHandle as _;
    use slint::platform::{Key, WindowEvent};

    use super::*;
    use crate::DialogKind;
    use crate::controller::testkit::Bench;

    /// A bench whose left folder holds `x.pdf`, which is chosen.
    fn bench(dir: &Path) -> Bench {
        i_slint_backend_testing::init_no_event_loop();
        let (left, right) = (dir.join("left"), dir.join("right"));
        std::fs::create_dir_all(&left).expect("made");
        std::fs::create_dir_all(&right).expect("made");
        let entries = [Entry::new("x.pdf", EntryKind::File)];
        let size = (1000.0, 700.0);
        let bench = Bench::new(&dir.join("bench"), &left, &right, &entries, size);
        bench
            .window
            .invoke_pane_menu_command(0, "select-all".into());
        bench
    }

    fn press(window: &MainWindow, key: impl Into<slint::SharedString>) {
        let text = key.into();
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    fn texts(window: &MainWindow) -> Vec<slint::SharedString> {
        window.get_convert_view().texts.iter().collect()
    }

    /// The pages are typed into the window's one field; what is no list keeps the button off and says
    /// so, and what is typed goes with the window.
    #[test]
    fn the_pages_are_typed_into_the_window() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench(dir.path());
        let window = &bench.window;
        window.invoke_pane_menu_command(0, "convert:pick".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Convert);
        let view = window.get_convert_view();
        assert!(!view.lock && !view.ok_enabled && !view.warns && !view.problem.is_empty());
        for key in ["1", "-"] {
            press(window, key);
        }
        let view = window.get_convert_view();
        assert_eq!(texts(window)[0], "1-");
        assert!(view.warns && !view.ok_enabled);
        // Enter starts nothing while something is wrong.
        press(window, Key::Return);
        assert_eq!(window.get_dialog(), DialogKind::Convert);
        press(window, "3");
        assert!(window.get_convert_view().ok_enabled);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::None);
        assert_eq!(texts(window), [""; 0]);
        bench.finish();
    }

    /// Tab goes from the password to the one more, the box and the buttons, and Space flips the box.
    #[test]
    fn the_password_is_typed_twice_and_can_be_shown() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench(dir.path());
        let window = &bench.window;
        window.invoke_pane_menu_command(0, "convert:lock".into());
        slint::platform::update_timers_and_animations();
        press(window, "a");
        press(window, Key::Tab);
        press(window, "b");
        assert_eq!(texts(window), ["a", "b"]);
        assert!(window.get_convert_view().warns);
        press(window, Key::Tab);
        press(window, " ");
        assert!(window.get_convert_view().shown);
        press(window, Key::Backtab);
        press(window, "a");
        let view = window.get_convert_view();
        assert_eq!(texts(window), ["a", "a"]);
        assert!(view.lock && view.ok_enabled && view.shown);
        press(window, Key::Escape);
        assert_eq!(texts(window), [""; 0]);
        bench.finish();
    }

    /// A window that opens later knows what the first one has found out.
    #[test]
    fn a_new_window_knows_the_program_for_videos() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench(dir.path());
        bench.controller().converts_media.set(true);
        let first = crate::windows::active().expect("the bench's window");
        let _beside = bench.beside();
        let second = crate::windows::others(first)[0];
        let knows = crate::windows::with(second, |c| c.converts_media.get());
        assert_eq!(knows, Some(true));
        bench.finish();
    }
}
