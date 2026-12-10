//! A folder another program asks the app to open (WINX-05): a second start of the app with a
//! folder, or the launcher. A child of [`state`](super), so these methods see the fields of
//! [`AppState`].
//!
//! Where it goes is the setting 보기 ▸ 설정 ▸ 밖에서 연 폴더 ([`OpenIn`]).

use super::AppState;
use crate::settings::OpenIn;

impl AppState {
    /// Where a folder another program asks the app to open goes (보기 ▸ 설정, WINX-05).
    pub fn open_in(&self) -> OpenIn {
        self.open_in
    }

    pub fn set_open_in(&mut self, open_in: OpenIn) {
        self.open_in = open_in;
    }
}
