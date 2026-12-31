use super::*;

/// A file of the user's, called `name`, with `text`.
fn file(dir: &Path, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("written");
    path
}

/// 오로라 with `from` as `to`.
fn aurora(from: &str, to: &str) -> String {
    let text = Builtin::Aurora.file();
    assert!(text.contains(from), "{from}");
    text.replacen(from, to, 1)
}

/// The value of `key` in the text of a theme, with its quotes.
fn value<'a>(text: &'a str, key: &str) -> &'a str {
    let line = text
        .lines()
        .find(|line| line.starts_with(&format!("{key} = ")));
    line.expect("the key").split_once(" = ").expect("a value").1
}

#[test]
fn every_built_in_theme_can_be_saved_changed_and_taken() {
    let (folder, config) = (
        tempfile::tempdir().expect("a dir"),
        tempfile::tempdir().expect("a dir"),
    );
    for theme in Builtin::ALL {
        let saved = save(Shown::Builtin(theme), folder.path(), config.path()).expect("saved");
        assert_eq!(saved, folder.path().join(format!("{}.toml", theme.name())));
        let taken = take(&saved, config.path()).unwrap_or_else(|why| panic!("{theme:?}: {why:?}"));
        assert_eq!(taken, theme.tokens());
        assert_eq!(load(config.path()), Ok(taken));
    }
    // The user's own is saved as it is, and never over a file that is there.
    let again = save(Shown::Own, folder.path(), config.path()).expect("saved");
    assert_eq!(
        again.file_name().and_then(|name| name.to_str()),
        Some("theme.toml")
    );
    let next = save(Shown::Own, folder.path(), config.path()).expect("saved");
    assert_ne!(next, again);
    assert_eq!(
        std::fs::read(&next).expect("read"),
        std::fs::read(&again).expect("read")
    );
}

#[test]
fn a_file_that_is_no_theme_says_why_and_leaves_the_one_that_is_there() {
    let (folder, config) = (
        tempfile::tempdir().expect("a dir"),
        tempfile::tempdir().expect("a dir"),
    );
    let good = file(folder.path(), "good.toml", Builtin::Dusk.file());
    take(&good, config.path()).expect("taken");
    let text = Builtin::Aurora.file();
    let accent = format!("accent = {}", value(text, "accent"));
    let panel = value(text, "panel").to_owned();
    let tokens = |error| Refused::Tokens(error);
    let cases: Vec<(&str, Vec<u8>, Refused)> = vec![
        (
            "empty",
            Vec::new(),
            tokens(ThemeError::Missing("theme".into())),
        ),
        (
            "missing",
            aurora(&format!("{accent}\n"), "").into(),
            tokens(ThemeError::Missing("color.accent".into())),
        ),
        (
            "unknown",
            aurora(&accent, &format!("{accent}\nglitter = 1")).into(),
            tokens(ThemeError::Unknown("color.glitter".into())),
        ),
        (
            "faint",
            aurora(
                &format!("\ntext = {}", value(text, "text")),
                &format!("\ntext = {panel}"),
            )
            .into(),
            Refused::Faint("color.text"),
        ),
        (
            "see-through",
            aurora(
                &format!("\ntext = {}", value(text, "text")),
                "\ntext = \"#F7F8FF10\"",
            )
            .into(),
            Refused::Faint("color.text"),
        ),
        (
            "see-through panel",
            aurora(&format!("\npanel = {panel}"), "\npanel = \"#10101800\"").into(),
            Refused::Faint("color.text"),
        ),
        ("large", vec![b'#'; 64 * 1024 + 1], Refused::TooLarge),
    ];
    for (name, bytes, why) in cases {
        let path = file(folder.path(), &format!("{name}.toml"), bytes);
        assert_eq!(take(&path, config.path()), Err(why.clone()), "{name}");
        // Said in one line, with the key when there is one.
        let said = crate::words::theme_file_refused(&why);
        assert!(!said.is_empty() && !said.contains('\n'), "{said}");
    }
    let invalid = file(
        folder.path(),
        "invalid.toml",
        aurora(&accent, "accent = \"teal\""),
    );
    let why = take(&invalid, config.path()).expect_err("no color");
    assert!(
        matches!(&why, Refused::Tokens(ThemeError::Invalid { key, .. }) if key == "color.accent")
    );
    for bytes in [&b"\xff\xfe\x00"[..], b"no = = toml"] {
        let path = file(folder.path(), "syntax.toml", bytes);
        let why = take(&path, config.path()).expect_err("no text");
        assert!(
            matches!(why, Refused::Tokens(ThemeError::Syntax(_))),
            "{why:?}"
        );
    }
    // Neither a folder nor a file that went.
    for path in [folder.path().to_path_buf(), folder.path().join("gone.toml")] {
        assert!(matches!(take(&path, config.path()), Err(Refused::Io(_))));
    }
    assert_eq!(load(config.path()), Ok(Builtin::Dusk.tokens()));
    // A good one that cannot be kept: the fault is not the file's.
    let gone = config.path().join("good.toml");
    std::fs::write(&gone, "a file, no folder").expect("written");
    assert!(matches!(take(&good, &gone), Err(Refused::NotKept(_))));
}

/// The key a notice names is the file's: it is cut, and brings no line of its own.
#[test]
fn a_key_of_the_file_is_told_short_and_in_one_line() {
    let key = format!("color.a\n{}", "b".repeat(500));
    let said = crate::words::theme_file_refused(&Refused::Tokens(ThemeError::Unknown(key)));
    assert!(!said.contains('\n') && said.chars().count() < 120, "{said}");
}

#[test]
fn a_mark_before_the_text_and_the_ends_of_windows_lines_do_no_harm() {
    let (folder, config) = (
        tempfile::tempdir().expect("a dir"),
        tempfile::tempdir().expect("a dir"),
    );
    let text = format!("\u{feff}{}", Builtin::Dew.file().replace('\n', "\r\n"));
    let path = file(folder.path(), "dew.toml", text);
    assert_eq!(take(&path, config.path()), Ok(Builtin::Dew.tokens()));
    assert_eq!(load(config.path()), Ok(Builtin::Dew.tokens()));
}

#[test]
fn own_theme_shows_once_there_is_one_and_the_themes_of_light_until_then() {
    let own = |dark| tokens(ThemeChoice::Own, dark, false);
    assert!(!is_there());
    assert_eq!(own(true), Builtin::Aurora.tokens());
    assert_eq!(own(false), Builtin::Hologram.tokens());
    keep(Builtin::Moon.tokens());
    assert_eq!(own(true), Builtin::Moon.tokens());
    assert_eq!(which(ThemeChoice::Own, true, false), Shown::Own);
    // The system's high contrast is for who needs it to read.
    assert_eq!(
        which(ThemeChoice::Own, true, true),
        Shown::Builtin(Builtin::HighContrast)
    );
    // Every other choice is as it was.
    assert_eq!(
        tokens(ThemeChoice::Glow, true, true),
        Builtin::HighContrast.tokens()
    );
}

/// THEME-06: whatever color the system has, it reads as text on the panels, and what is written on it
/// reads too; the themes with colors of their own keep them.
#[test]
fn the_accent_of_the_system_reads_in_the_plain_themes() {
    let reads = |front: Rgba, back: Rgba| theme::contrast(front, back);
    for theme in [Builtin::Light, Builtin::Dark] {
        for rgb in 0..512u32 {
            let part = |shift: u32| u8::try_from((rgb >> shift & 7) * 36).expect("a byte");
            let accent = Rgba::rgb(part(6), part(3), part(0));
            let color = with_accent(theme.tokens(), accent).color;
            for (front, back) in [
                (color.accent, color.panel),
                (color.accent, color.bg),
                (color.on_accent, color.accent),
                (color.text, color.selection),
                (color.muted, color.selection),
                (color.on_text_selection, color.text_selection),
            ] {
                let is = reads(front, back);
                assert!(
                    is >= 4.5,
                    "{theme:?} {accent:?}: {front:?} on {back:?} is {is:.2}"
                );
            }
        }
    }
    assert!(set_accent(Some([0, 120, 215])));
    assert!(!set_accent(Some([0, 120, 215])));
    let shown = |choice| tokens(choice, true, false).color.accent;
    assert_ne!(
        shown(ThemeChoice::Dark),
        Builtin::Dark.tokens().color.accent
    );
    assert_eq!(shown(ThemeChoice::System), shown(ThemeChoice::Dark));
    assert_eq!(
        shown(ThemeChoice::Aurora),
        Builtin::Aurora.tokens().color.accent
    );
    assert_eq!(
        shown(ThemeChoice::HighContrast),
        Builtin::HighContrast.tokens().color.accent
    );
    assert!(set_accent(None));
    assert_eq!(
        shown(ThemeChoice::Dark),
        Builtin::Dark.tokens().color.accent
    );
}

#[test]
fn a_theme_is_a_toml_file_by_its_name() {
    for name in ["a.toml", "오로라.TOML", "x.y.Toml"] {
        assert!(is_named_so(name), "{name}");
    }
    for name in ["toml", ".toml", "a.toml.bak", "a.txt", ""] {
        assert!(!is_named_so(name), "{name}");
    }
}
