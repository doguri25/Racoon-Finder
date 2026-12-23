//! An install of 0.7.1 or before kept its data under the app's earlier names (PRD Q1,
//! `rf_core::identity::EARLIER_*`). The app moves it to the current names first of all, on every
//! path into the app (`--cleanup` and `--winx` too, but not in the run that only reads a PDF file
//! and touches no data), before anything reads or makes the current
//! folders: the language of the start reads the settings, the clean removal deletes the current
//! folders, and `--winx on` writes the ledger, which the installer runs on the first start after
//! an upgrade ([`rf_core::AppPaths::move_earlier_data`]). Nothing moves while an app runs on the
//! data, as its instance lock is held: the earlier app, or this one on what a move left. What
//! was not moved, the app uses where it is for this run, as every [`rf_core::AppPaths::detect`]
//! that follows finds it there, so a second start finds the app that runs there and shows it; the
//! next start tries the move again.

use rf_core::AppPaths;

/// Moves the earlier install's data to the current names and says on standard error what was
/// done; the app keeps no log of its own. Folders that cannot be located move nothing: the start
/// that follows says why it cannot go on.
#[expect(
    clippy::print_stderr,
    reason = "what became of an earlier install's data goes to the terminal the app runs from"
)]
pub fn move_data() {
    let Ok(paths) = AppPaths::detect() else {
        return;
    };
    for outcome in paths.move_earlier_data() {
        eprintln!("earlier install: {outcome}");
    }
}

#[cfg(test)]
mod tests {
    /// The app's `main`.
    const MAIN: &str = include_str!("main.rs");

    #[test]
    fn main_moves_the_earlier_data_before_anything_else() {
        let body = &MAIN[MAIN.find("fn main()").expect("a main")..];
        let at = |what: &str| {
            body.find(what)
                .unwrap_or_else(|| panic!("main has no {what}"))
        };
        let moved = at("earlier::move_data();");
        // The run that reads a PDF file has ended before that.
        assert!(at("apart::begin(&args)") < moved);
        for later in [
            "i18n::init",
            "cleanup::parse",
            "switch::parse",
            "start::parse",
            "rf_ui::run",
        ] {
            assert!(
                moved < at(later),
                "main moves the earlier data after {later}"
            );
        }
    }
}
