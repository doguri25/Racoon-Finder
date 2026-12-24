//! The launch agents of the current user (macOS): the files of `~/Library/LaunchAgents`, each a
//! program that the system starts as the user signs in.
//!
//! The app writes a file of its own there rather than registering one inside its bundle
//! (`SMAppService`). That registration holds the code signature of the app it was made by, and the
//! app is signed ad hoc: every update would be another app to it. The file names the program by
//! its path alone. The system lists both kinds among the login items of its settings, where the
//! user can switch them off; a file that is switched off there stays as it is.
//!
//! A file is only written or removed: what the system started or loaded stays until the user
//! signs out, the app itself above all.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rf_core::identity::BUNDLE_ID;

use super::SystemBackend;
use crate::change::{Before, Change, ServiceKind, Target, Value, owns_domain};
use crate::error::LedgerError;
use crate::store::io_error;

/// The mode of the file: the system refuses one that others may write.
const MODE: u32 = 0o644;

/// The [`SystemBackend`] of the launch agents in one folder. A change names an agent of the app's
/// own (its bundle ID with a name after it), and its value is what the agent runs
/// ([`Value::Program`]). Any other target is [`LedgerError::Unsupported`].
///
/// What was there before is never kept: a file of the app's own name that the ledger does not
/// know is one an earlier copy of the app left, and goes with the change.
#[derive(Clone, Debug)]
pub struct LaunchAgents {
    folder: PathBuf,
}

impl LaunchAgents {
    /// The agents in `folder`, which is made when the first is written.
    pub fn in_folder(folder: PathBuf) -> LaunchAgents {
        LaunchAgents { folder }
    }

    /// The file of the agent `change` names.
    fn file(&self, change: &Change) -> Result<PathBuf, LedgerError> {
        change.validate()?;
        match &change.target {
            Target::Service {
                service: ServiceKind::LaunchAgent,
                name,
            } => {
                if owns_domain(name) && name != BUNDLE_ID {
                    Ok(self.folder.join(format!("{name}.plist")))
                } else {
                    Err(LedgerError::InvalidTarget(name.clone()))
                }
            }
            other => Err(LedgerError::Unsupported(format!(
                "{other} is not a launch agent"
            ))),
        }
    }

    fn write(&self, file: &Path, content: &str) -> Result<(), LedgerError> {
        fs::create_dir_all(&self.folder)
            .map_err(|error| io_error("create_dir_all", &self.folder, error))?;
        // The system reads the files that end in `.plist` alone.
        let made = file.with_extension("new");
        let written = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(MODE)
            .open(&made)
            .and_then(|mut out| {
                // Whatever the process masks, or a file left there had.
                out.set_permissions(fs::Permissions::from_mode(MODE))?;
                out.write_all(content.as_bytes())?;
                out.sync_all()
            })
            .and_then(|()| fs::rename(&made, file));
        written.map_err(|error| {
            let _ = fs::remove_file(&made);
            io_error("write", file, error)
        })
    }
}

/// Removes the file. The folder stays, empty too: it is the user's.
fn remove(file: &Path) -> Result<(), LedgerError> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(io_error("remove_file", file, error))
        }
        _ => Ok(()),
    }
}

/// The property list of the agent `name` that runs `program`: once as the user signs in, in the
/// session that has a screen, with the priority of an app. What the app has started outlives it.
fn agent(name: &str, program: &Value) -> Result<String, LedgerError> {
    let Value::Program { path, args } = program else {
        return Err(LedgerError::InvalidValue(format!(
            "{program:?} is no program"
        )));
    };
    let mut words = String::new();
    for word in std::iter::once(path).chain(args) {
        words.push_str("\t\t<string>");
        words.push_str(&escaped(word)?);
        words.push_str("</string>\n");
    }
    let name = escaped(name)?;
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{name}</string>
	<key>ProgramArguments</key>
	<array>
{words}	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>AbandonProcessGroup</key>
	<true/>
	<key>AssociatedBundleIdentifiers</key>
	<string>{BUNDLE_ID}</string>
</dict>
</plist>
"#
    ))
}

/// `text` as the content of an XML element. XML has no way to write a control character.
fn escaped(text: &str) -> Result<String, LedgerError> {
    if text.contains(char::is_control) {
        return Err(LedgerError::InvalidValue(format!(
            "{text:?} has a control character"
        )));
    }
    Ok(text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

impl SystemBackend for LaunchAgents {
    fn capture(&mut self, change: &Change) -> Result<Before, LedgerError> {
        self.file(change).map(|_| Before::default())
    }

    fn apply(&mut self, change: &Change) -> Result<(), LedgerError> {
        let file = self.file(change)?;
        match (&change.target, &change.value) {
            (Target::Service { name, .. }, Some(program)) => {
                self.write(&file, &agent(name, program)?)
            }
            _ => remove(&file),
        }
    }

    /// Whatever `before` says, which a tampered ledger file may have: there is nothing to put
    /// back.
    fn restore(&mut self, change: &Change, _before: &Before) -> Result<(), LedgerError> {
        remove(&self.file(change)?)
    }

    fn is_applied(&mut self, change: &Change) -> Result<bool, LedgerError> {
        let file = self.file(change)?;
        let gone = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
        match (&change.target, &change.value) {
            (Target::Service { name, .. }, Some(program)) => {
                let wanted = agent(name, program)?;
                match fs::read(&file) {
                    Ok(content) => Ok(content == wanted.as_bytes()),
                    Err(error) if gone(&error) => Ok(false),
                    Err(error) => Err(io_error("read", &file, error)),
                }
            }
            // Whatever is there, one that cannot be read too.
            _ => match fs::symlink_metadata(&file) {
                Ok(_) => Ok(false),
                Err(error) if gone(&error) => Ok(true),
                Err(error) => Err(io_error("symlink_metadata", &file, error)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use rf_core::{AppPaths, BaseDirs, Os};

    use super::*;
    use crate::ledger::Ledger;

    fn change(path: &str) -> Change {
        Change::service(
            ServiceKind::LaunchAgent,
            &format!("{BUNDLE_ID}.waiting"),
            Some(Value::Program {
                path: path.to_owned(),
                args: vec!["--wait".to_owned()],
            }),
        )
        .expect("a change")
    }

    fn mode(file: &Path) -> u32 {
        fs::metadata(file).expect("there").permissions().mode() & 0o777
    }

    #[test]
    fn an_agent_is_one_file_that_the_ledger_takes_away_again() {
        let root = tempfile::tempdir().expect("a temp dir");
        let base = BaseDirs {
            home: Some(root.path().join("home")),
            app_data: None,
            local_app_data: None,
            temp: root.path().join("tmp"),
        };
        let exe = root.path().join("The.app/Contents/MacOS/the");
        let paths = AppPaths::resolve(Os::MacOs, &exe, &base).expect("the layout");
        paths.ensure_dirs().expect("folders");
        let folder = root.path().join("LaunchAgents");
        let file = folder.join(format!("{BUNDLE_ID}.waiting.plist"));
        let open = || {
            let agents = LaunchAgents::in_folder(folder.clone());
            Ledger::open(&paths, Box::new(agents)).expect("opened").0
        };

        let mut ledger = open();
        ledger
            .apply("waiting", change("/Apps/A & B.app/a"))
            .expect("made");
        let text = fs::read_to_string(&file).expect("the file");
        for part in [
            "<string>/Apps/A &amp; B.app/a</string>\n\t\t<string>--wait</string>",
            &format!("<key>Label</key>\n\t<string>{BUNDLE_ID}.waiting</string>"),
            "<key>RunAtLoad</key>\n\t<true/>",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert_eq!(mode(&file), 0o644);
        assert_eq!(fs::read_dir(&folder).expect("the folder").count(), 1);
        assert!(ledger.in_place("waiting").expect("asked"));

        // Another start knows it, and takes it away; the folder is the user's.
        let mut ledger = open();
        assert_eq!(ledger.revert_group("waiting").failed.len(), 0);
        assert_eq!(fs::read_dir(&folder).expect("the folder").count(), 0);
        assert_eq!(ledger.entries(), []);

        // One whose text is not the app's any more is still the app's by its name.
        ledger
            .apply("waiting", change("/Apps/The.app/a"))
            .expect("made");
        fs::write(&file, "rewritten").expect("written");
        assert!(!ledger.in_place("waiting").expect("asked"));
        assert_eq!(ledger.revert_group("waiting").reverted.len(), 1);
        assert!(!file.exists());

        // So is one that the ledger does not know: it learns of it, and takes it away.
        let any = || change("/Apps/The.app/a");
        assert!(!ledger.adopt("waiting", any(), Vec::new()).expect("asked"));
        fs::write(&file, "of an earlier copy").expect("written");
        assert!(ledger.adopt("waiting", any(), Vec::new()).expect("asked"));
        assert!(!ledger.adopt("waiting", any(), Vec::new()).expect("asked"));
        let mut ledger = open();
        assert_eq!(ledger.revert_group("waiting").reverted.len(), 1);
        assert!(!file.exists());
    }

    #[test]
    fn what_an_earlier_copy_left_goes_and_the_other_agents_stay() {
        let root = tempfile::tempdir().expect("a temp dir");
        let mut agents = LaunchAgents::in_folder(root.path().to_owned());
        let file = root.path().join(format!("{BUNDLE_ID}.waiting.plist"));
        let other = root.path().join("com.example.other.plist");
        fs::write(&file, "an older one").expect("written");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).expect("set");
        fs::write(&other, "theirs").expect("written");
        let change = change("/Apps/The.app/the");
        assert!(!agents.is_applied(&change).expect("asked"));
        let before = agents.capture(&change).expect("captured");
        assert_eq!(before, Before::default());
        agents.apply(&change).expect("made");
        assert!(agents.is_applied(&change).expect("asked"));
        assert_eq!(mode(&file), 0o644);
        agents.restore(&change, &before).expect("put back");
        // Again, as after a crash: nothing is left to do.
        agents.restore(&change, &before).expect("put back");
        assert!(!file.exists());
        assert_eq!(fs::read_to_string(&other).expect("theirs"), "theirs");
    }

    #[test]
    fn only_the_app_s_own_agents_are_touched() {
        let root = tempfile::tempdir().expect("a temp dir");
        let mut agents = LaunchAgents::in_folder(root.path().to_owned());
        let named = |name: &str| Change::service(ServiceKind::LaunchAgent, name, None);
        for name in ["com.example.other", BUNDLE_ID, &format!("{BUNDLE_ID}x")] {
            let change = named(name).expect("a change");
            assert!(
                matches!(agents.apply(&change), Err(LedgerError::InvalidTarget(_))),
                "{name}"
            );
        }
        let service = Change::service(ServiceKind::WindowsService, &format!("{BUNDLE_ID}.a"), None);
        let refused = agents.apply(&service.expect("a change"));
        assert!(matches!(refused, Err(LedgerError::Unsupported(_))));
        let odd = change("/Apps/a\u{1}/the");
        assert!(matches!(
            agents.apply(&odd),
            Err(LedgerError::InvalidValue(_))
        ));
        assert_eq!(fs::read_dir(root.path()).expect("the folder").count(), 0);
    }
}
