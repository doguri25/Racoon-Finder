//! What 보기 ▸ 테마 ▸ 내 테마 does (THEME-05), and 시스템 강조색 쓰기 beside it (THEME-06). What the
//! windows show of both is kept in [`crate::own_theme`].

use std::path::Path;

use slint::ComponentHandle;
use slint::winit_030::WinitWindowAccessor;

use super::{Controller, spawn_worker};
use crate::own_theme::{self, Refused};
use crate::settings::{Look, ThemeChoice};
use crate::state::AppState;
use crate::state::view_menu::OwnThemeFacts;
use crate::theme::Tokens;
use crate::ui_bridge::post;
use crate::{MainWindow, windows, words};

/// Reads the user's own theme, before the first window shows. Whether `chosen` is that one and it
/// cannot be used.
pub(crate) fn at_start(config_dir: &Path, chosen: ThemeChoice) -> bool {
    if let Ok(tokens) = own_theme::load(config_dir) {
        own_theme::keep(tokens);
        return false;
    }
    chosen == ThemeChoice::Own
}

impl Controller {
    /// What the menu offers.
    pub(super) fn own_theme_facts(&self) -> OwnThemeFacts {
        let look = self.look.get();
        let state = self.state.borrow();
        let state = state.as_ref();
        OwnThemeFacts {
            is_there: own_theme::is_there(),
            can_use: state.is_some_and(|state| state.theme_file().is_some()),
            can_save: state.is_some_and(|state| state.folder_to_write().is_some()),
            follows_accent: look.follow_accent,
            takes_accent: own_theme::takes_accent(look.theme),
        }
    }

    /// 선택한 파일을 내 테마로 쓰기 (`use`), or 지금 테마를 이 폴더에 파일로 저장 (`save`).
    pub(super) fn theme_file_chosen(&self, what: &str) {
        match what {
            "use" => self.use_theme_file(),
            "save" => self.save_theme_file(),
            _ => {}
        }
    }

    fn use_theme_file(&self) {
        let file = self.state.borrow().as_ref().and_then(AppState::theme_file);
        let Some(file) = file else {
            return;
        };
        let id = self.id;
        let config_dir = self.saver.config_dir().to_path_buf();
        spawn_worker(id, "rf-ui-theme", move || {
            let taken = own_theme::take(&file, &config_dir);
            let name = name_of(&file);
            // Told to the app: the window that asked may have closed meanwhile.
            windows::post_app(move || {
                windows::with_active(|c| c.theme_file_taken(&name, taken));
            });
        });
    }

    /// The file `name` was read: it is the theme of every window now, or a notice says why not and
    /// all stays as it was.
    fn theme_file_taken(&self, name: &str, taken: Result<Tokens, Refused>) {
        match taken {
            Ok(tokens) => {
                own_theme::keep(tokens);
                self.choose_theme(ThemeChoice::Own);
                // Chosen before already, or by another window: the choice is the same, not the theme.
                windows::for_each(Controller::show_theme_again);
                self.notice(&words::theme_file_taken(name));
            }
            Err(why) => self.notice(&words::theme_file_refused(&why)),
        }
    }

    fn save_theme_file(&self) {
        let folder = self
            .state
            .borrow()
            .as_ref()
            .and_then(AppState::folder_to_write);
        let Some(folder) = folder else {
            return;
        };
        let high_contrast = rf_platform::desktop::high_contrast();
        let system_dark = self.lamp.system_dark.get();
        let shown = own_theme::which(self.look.get().theme, system_dark, high_contrast);
        let id = self.id;
        let config_dir = self.saver.config_dir().to_path_buf();
        spawn_worker(id, "rf-ui-theme", move || {
            let saved = own_theme::save(shown, &folder, &config_dir);
            post(id, move |c| {
                c.notice(&match saved {
                    Ok(path) => words::theme_file_saved(&name_of(&path)),
                    Err(kind) => words::theme_file_not_saved(kind),
                });
            });
        });
    }

    /// 시스템 강조색 쓰기 was chosen: on or off.
    pub(super) fn accent_chosen(&self) {
        let look = self.look.get();
        self.look.set(Look {
            follow_accent: !look.follow_accent,
            ..look
        });
        self.plan_save();
        if look.follow_accent {
            Self::accent_is(None);
        } else {
            self.ask_accent();
        }
    }

    /// Asks the system its accent color, on a worker: on Linux its answer may take a moment. Asked as
    /// a window shows and each time it comes to the front, while a theme takes it.
    pub(super) fn ask_accent(&self) {
        let look = self.look.get();
        // A window of the tests' backend asks the system nothing.
        let real = |window: MainWindow| window.window().with_winit_window(|_| ()).is_some();
        if !look.follow_accent
            || !own_theme::takes_accent(look.theme)
            || !self.window.upgrade().is_some_and(real)
        {
            return;
        }
        let id = self.id;
        spawn_worker(id, "rf-ui-accent", move || {
            let accent = rf_platform::desktop::accent_color();
            post(id, move |c| {
                // It may have been turned off meanwhile.
                if c.look.get().follow_accent {
                    Self::accent_is(accent);
                }
            });
        });
    }

    /// The accent color the plain themes have from now on, or their own.
    fn accent_is(accent: Option<[u8; 3]>) {
        if own_theme::set_accent(accent) {
            windows::for_each(Controller::show_theme_again);
        }
    }
}

/// The name of the file at `path`, to be shown.
fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
