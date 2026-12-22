//! The window that makes an archive (압축하기…, ARC-03): what it calls, and its passwords, which leave
//! the screen's view with it.

use rf_vfs::{PackFormat, Strength};
use slint::Model as _;

use super::with;
use crate::pack::{PackField, Split};
use crate::state::AppState;
use crate::windows::WindowId;
use crate::{MainWindow, PackView};

/// The callbacks of the window that makes an archive (압축하기…): the text of a field, a choice, 바꾸기…
/// and 압축하기.
pub(super) fn connect(window: &MainWindow, id: WindowId) {
    window.on_pack_edited(move |field, text| {
        let field = usize::try_from(field).ok();
        if let Some(field) = field.and_then(|at| PackField::ALL.get(at)) {
            with(id, |c| {
                c.update(|state| {
                    state.pack_edited(*field, &text);
                    Vec::new()
                });
            });
        }
    });
    window.on_pack_chosen(move |name, value| {
        let at = usize::try_from(value).unwrap_or(0);
        let on = value != 0;
        with(id, |c| {
            c.update(|state| {
                state.pack_changed(|form| match name.as_str() {
                    "format" => form.format = PackFormat::ALL.get(at).copied().unwrap_or_default(),
                    "strength" => {
                        form.strength = Strength::ALL.get(at).copied().unwrap_or_default();
                    }
                    "shown" => form.shown = on,
                    "names" => form.names = on,
                    "split" => form.split = Split::ALL.get(at).copied().unwrap_or_default(),
                    _ => {}
                });
                Vec::new()
            });
        });
    });
    window.on_pack_elsewhere(move || {
        with(id, |c| c.update(AppState::pack_elsewhere));
    });
    window.on_pack_accepted(move || {
        with(id, |c| c.update(AppState::pack_confirmed));
    });
}

/// The window that makes an archive closed: its passwords do not stay in the screen's view. It
/// keeps its number, whose change would give the closing window the keys.
pub(super) fn forget_texts(window: &MainWindow) {
    let shown = window.get_pack_view();
    if shown.texts.row_count() > 0 {
        window.set_pack_view(PackView {
            serial: shown.serial,
            ..PackView::default()
        });
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rf_core::{Entry, EntryKind};
    use slint::ComponentHandle as _;
    use slint::platform::{Key, WindowEvent};

    use super::*;
    use crate::controller::testkit::Bench;
    use crate::dialogs::Modal;
    use crate::{DialogKind, windows};

    /// A bench whose left folder holds `x.txt`, which is chosen.
    fn bench(dir: &Path) -> Bench {
        i_slint_backend_testing::init_no_event_loop();
        let (left, right) = (dir.join("left"), dir.join("right"));
        std::fs::create_dir_all(&left).expect("made");
        std::fs::create_dir_all(&right).expect("made");
        let entries = [Entry::new("x.txt", EntryKind::File)];
        let size = (1000.0, 700.0);
        let bench = Bench::new(&dir.join("bench"), &left, &right, &entries, size);
        bench
            .window
            .invoke_pane_menu_command(0, "select-all".into());
        bench
    }

    fn press(window: &MainWindow, key: Key) {
        let text = slint::SharedString::from(key);
        let window = window.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        slint::platform::update_timers_and_animations();
    }

    /// The picker over the window has the keys, and gives them back; the texts of the window are
    /// as they were, and its password does not stay in the view behind the picker or at the end.
    #[test]
    fn the_picker_over_the_window_has_the_keys() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench(dir.path());
        let window = &bench.window;
        let texts = || window.get_pack_view().texts.iter().collect::<Vec<_>>();
        window.invoke_pane_menu_command(0, "pack".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(window.get_dialog(), DialogKind::Pack);
        window.invoke_pack_edited(1, "secret".into());
        assert_eq!(texts()[..2], ["x", "secret"]);

        press(window, Key::Tab);
        press(window, Key::Return);
        assert_eq!(window.get_dialog(), DialogKind::Pick);
        assert_eq!(texts(), [""; 0]);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::Pack);
        assert_eq!(texts()[..2], ["x", "secret"]);
        press(window, Key::Escape);
        assert_eq!(window.get_dialog(), DialogKind::None);
        assert_eq!(texts(), [""; 0]);
        bench.finish();
    }

    /// Each choice of the window by its name.
    #[test]
    fn the_choices_reach_the_window_s_form() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = bench(dir.path());
        let window = &bench.window;
        window.invoke_pane_menu_command(0, "pack".into());
        for (name, value) in [
            ("format", 1),
            ("strength", 3),
            ("shown", 1),
            ("names", 1),
            ("split", 2),
        ] {
            window.invoke_pack_chosen(name.into(), value);
        }
        let form = windows::with_active(|c| match c.state.borrow().as_ref()?.modal() {
            Some(Modal::Pack(draft)) => Some(draft.form.clone()),
            _ => None,
        });
        let form = form.flatten().expect("the window");
        assert_eq!(
            (form.format, form.strength, form.split),
            (PackFormat::SevenZ, Strength::Best, Split::Mb25)
        );
        assert!(form.shown && form.names);
        let view = window.get_pack_view();
        assert_eq!((view.format, view.strength, view.split), (1, 3, 2));
        assert_eq!(view.ending, ".7z");
        bench.finish();
    }
}
