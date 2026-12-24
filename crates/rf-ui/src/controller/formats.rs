//! What 보기 ▸ 설정 ▸ 날짜와 크기 changes: how every window writes dates and sizes (I18N-03).

use std::sync::Arc;

use super::Controller;
use crate::format::{self, Style};
use crate::i18n;
use crate::settings::{DateStyle, FormatSettings, SizeStyle};
use crate::windows::{self, with};

/// The words and the style a text was made with: one made with others is made again.
pub(super) type WrittenBy = (u64, Arc<Style>);

/// What a text that is made now is made with.
pub(super) fn written_by() -> WrittenBy {
    (i18n::generation(), format::style())
}

/// The windows write as `settings` say from now on, and as the system says it writes now. Says whether
/// that is otherwise than before.
pub(crate) fn write_by(settings: FormatSettings) -> bool {
    let region = rf_platform::region();
    format::use_style(Style::new(settings, region.as_ref()))
}

impl Controller {
    /// What the menu says.
    pub(super) fn format_settings(&self) -> FormatSettings {
        self.settings.borrow().format
    }

    /// The choice `name` of the group `group` of the menu was made
    /// ([`crate::state::view_menu`]): the settings keep it, and every window writes so at once. The one
    /// that is chosen already asks the system again, whose settings may be other ones by now.
    pub(super) fn format_chosen(&self, group: &str, name: &str) {
        let before = self.format_settings();
        let mut chosen = before;
        match (group, name) {
            ("dates", "system") => chosen.dates = DateStyle::System,
            ("dates", "iso") => chosen.dates = DateStyle::Iso,
            ("sizes", "kb") => chosen.sizes = SizeStyle::Kb,
            ("sizes", "kib") => chosen.sizes = SizeStyle::Kib,
            ("sizes", "decimal") => chosen.sizes = SizeStyle::Decimal,
            _ => return,
        }
        if chosen != before {
            self.settings.borrow_mut().format = chosen;
            self.plan_save();
        }
        if write_by(chosen) {
            self.reword();
            for other in windows::others(self.id) {
                with(other, Controller::reword);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::Bench;
    use super::*;
    use crate::format::format_size;
    use crate::state::menu::{MenuItem, MenuKind};
    use crate::state::view_menu::{ViewMenuFacts, view_menu};

    /// The marked items of `items` and of the menus below them that are of 날짜와 크기, by what they ask
    /// for.
    fn marked(items: &[MenuItem], found: &mut Vec<String>) {
        for item in items {
            let id = item.id.as_str().trim_end_matches(";done");
            if item.checked == Some(true) && (id.starts_with("dates:") || id.starts_with("sizes:"))
            {
                found.push(id.to_owned());
            }
            if let MenuKind::Submenu(below) = &item.kind {
                marked(below, found);
            }
        }
    }

    #[test]
    fn each_choice_of_the_menu_is_kept_marked_and_written_by() {
        i_slint_backend_testing::init_no_event_loop();
        let dir = tempfile::tempdir().expect("a temporary folder");
        let bench = Bench::new(dir.path(), dir.path(), dir.path(), &[], (1280.0, 800.0));
        let marks = || {
            let kept = bench.controller().snapshot().expect("the settings").0;
            assert_eq!(bench.controller().format_settings(), kept.format);
            let facts = ViewMenuFacts {
                format: kept.format,
                ..ViewMenuFacts::default()
            };
            let menu = view_menu(&facts, &|word| word.to_owned(), &|_| String::new());
            let mut found = Vec::new();
            marked(&menu, &mut found);
            found
        };
        bench.controller().format_chosen("sizes", "kb");
        assert_eq!(marks(), ["dates:system", "sizes:kb"]);
        for (name, shown) in [("kib", "2 KiB"), ("decimal", "2 KB"), ("kb", "2 KB")] {
            bench.controller().format_chosen("sizes", name);
            assert_eq!(
                marks(),
                ["dates:system".to_owned(), format!("sizes:{name}")]
            );
            assert_eq!(format_size(2_048), shown);
            assert_eq!(
                format::style().thousand(),
                if name == "decimal" { 1000 } else { 1024 }
            );
        }
        for name in ["iso", "system"] {
            bench.controller().format_chosen("dates", name);
            assert_eq!(marks(), [format!("dates:{name}"), "sizes:kb".to_owned()]);
        }
        // What no menu asks for changes nothing.
        bench.controller().format_chosen("dates", "runes");
        assert_eq!(marks(), ["dates:system", "sizes:kb"]);
        bench.finish();
        format::use_style(Style::default());
    }
}
