//! What 보기 ▸ 설정 ▸ 복사와 이동 changes: which transfers are read back and compared, by what
//! (XFER-08), which jobs run at the same time (XFER-02), and whether copies join split names
//! (I18N-04).

use rf_jobs::Scheduling;

use super::Controller;
use crate::settings::{TransferSettings, Verified, VerifyWith};
use crate::state::AppState;

impl Controller {
    /// What the menu says; `None` before the panes show.
    pub(super) fn transfer_settings(&self) -> Option<TransferSettings> {
        let state = self.state.borrow();
        state.as_ref().map(AppState::transfer_settings)
    }

    /// 풀어진 한글 이름 합치기 of the menu is turned on or off.
    pub(super) fn toggle_transfers_compose(&self) {
        self.update(|state| {
            let mut settings = state.transfer_settings();
            settings.compose_names = !settings.compose_names;
            state.change_transfer_settings(settings)
        });
    }

    /// The choice `name` of the group `group` of the menu was made
    /// ([`crate::state::view_menu`]).
    pub(super) fn transfers_chosen(&self, group: &str, name: &str) {
        self.update(|state| {
            let mut settings = state.transfer_settings();
            match (group, name) {
                ("verify", "moves") => settings.verify = Verified::Moves,
                ("verify", "always") => settings.verify = Verified::Always,
                ("verify", "never") => settings.verify = Verified::Never,
                ("verify-with", "xxh3") => settings.verify_with = VerifyWith::Xxh3,
                ("verify-with", "blake3") => settings.verify_with = VerifyWith::Blake3,
                ("verify-with", "sha256") => settings.verify_with = VerifyWith::Sha256,
                ("order", "auto") => settings.scheduling = Scheduling::Auto,
                ("order", "together") => settings.scheduling = Scheduling::Together,
                ("order", "in-order") => settings.scheduling = Scheduling::InOrder,
                _ => return Vec::new(),
            }
            state.change_transfer_settings(settings)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Bench;
    use crate::settings::TransferSettings;
    use crate::state::menu::{MenuItem, MenuKind};
    use crate::state::view_menu::{ViewMenuFacts, view_menu};

    /// The marked items of `items` and of the menus below them that are of 복사한 뒤 확인 or 작업
    /// 순서, by what they ask for.
    fn marked(items: &[MenuItem], found: &mut Vec<String>) {
        for item in items {
            let id = item.id.as_str().trim_end_matches(";done");
            let ours = ["verify:", "verify-with:", "order:"];
            if item.checked == Some(true) && ours.iter().any(|group| id.starts_with(group)) {
                found.push(id.to_owned());
            }
            if let MenuKind::Submenu(below) = &item.kind {
                marked(below, found);
            }
        }
    }

    #[test]
    fn each_choice_of_the_menu_is_kept_and_marked() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let marks = || {
            let kept = bench.controller().snapshot().expect("the settings").0;
            assert_eq!(bench.controller().transfer_settings(), Some(kept.transfers));
            let facts = ViewMenuFacts {
                transfers: kept.transfers,
                ..ViewMenuFacts::default()
            };
            let menu = view_menu(&facts, &|word| word.to_owned(), &|_| String::new());
            let mut found = Vec::new();
            marked(&menu, &mut found);
            found
        };
        let usual = ["verify:moves", "verify-with:xxh3", "order:auto"];
        assert_eq!(marks(), usual);
        for (at, names) in [
            (0, ["always", "never", "moves"]),
            (1, ["blake3", "sha256", "xxh3"]),
            (2, ["together", "in-order", "auto"]),
        ] {
            let group = usual[at].split_once(':').expect("a group").0;
            for name in names {
                bench.controller().transfers_chosen(group, name);
                let mut expected = usual.map(str::to_owned);
                expected[at] = format!("{group}:{name}");
                assert_eq!(marks(), expected);
            }
        }
        let kept = bench.controller().transfer_settings();
        assert_eq!(kept, Some(TransferSettings::default()));
        bench.finish();
    }
}
