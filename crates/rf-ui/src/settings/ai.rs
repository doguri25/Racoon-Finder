//! What the person chose about the services of AI (보기 ▸ 설정 ▸ AI…, AI-01 to AI-04): the table `ai` of
//! the settings file.
//!
//! - **A key is never in it.** A text that looks like one, which somebody wrote there by hand, is not
//!   taken, and the next save leaves it out: the file is copied to other computers and into backups.
//! - **Each value is read for itself.** One that this version cannot read costs its own value alone, as
//!   everywhere in the settings, but not where that would send something to somebody else, or send more: with
//!   a service that is not known, or a list of folders that cannot be read, AI is off. That list goes back
//!   into the file as it was.
//! - What Gemini does with what it gets depends on whether its key is paid for. That is kept beside the key
//!   ([`crate::ai::desk`]), and not here: the file of another computer knows nothing of the key of this one.

use rf_ai::{Grade, Service, To, looks_like};
use rf_core::Secret;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use toml::{Table, Value};

use crate::ai::desk::{Given, Kept};
use crate::ai::never;

/// The fewest letters that a key has. It tells one from a word that only begins like one.
const SHORTEST_KEY: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Table", into = "Table")]
pub struct AiSettings {
    /// Nothing of AI is seen, read or started while it is off.
    pub on: bool,
    /// The one that is asked.
    pub service: Service,
    /// How good the answers are to be, and what they cost.
    pub grade: Grade,
    /// The folders whose files are never sent.
    pub never: NeverList,
    /// What the person has read once of what becomes of what they type ([`AiSettings::is_told`]).
    pub told: Vec<String>,
    /// The services that the system's store has a key for. Only a hint, for the windows, which do not wait
    /// for the store: the file can come from another computer, and the store knows.
    pub keyed: Vec<Service>,
    /// The services whose key is kept until the app ends. It is not written.
    pub this_run: Vec<Service>,
    /// The language that was translated into last, by its id. Empty: none was yet.
    pub language: String,
    /// The keys of a newer version.
    pub extra: Table,
}

/// The folders whose files are never sent.
#[derive(Clone, Debug, PartialEq)]
pub enum NeverList {
    /// Each as `VPath::parse` reads it.
    Known(Vec<String>),
    /// What the file says in its place, which goes back into it as it was. Nothing is sent: nobody knows what
    /// the person wanted to keep.
    Unread(Value),
}

impl Default for AiSettings {
    fn default() -> AiSettings {
        AiSettings {
            on: false,
            service: Service::Claude,
            grade: Grade::default(),
            never: NeverList::default(),
            told: Vec::new(),
            keyed: Vec::new(),
            this_run: Vec::new(),
            language: String::new(),
            extra: Table::new(),
        }
    }
}

impl Default for NeverList {
    fn default() -> NeverList {
        NeverList::Known(Vec::new())
    }
}

impl NeverList {
    /// The list in `value`: of texts that each name a folder. With anything else in it none of it is taken,
    /// as the rest would look like all of it.
    fn read(value: Value) -> NeverList {
        let folders = value.as_array().and_then(|list| {
            let folders = list.iter().map(|folder| {
                let folder = folder.as_str()?;
                never::names_a_folder(folder).then(|| folder.to_owned())
            });
            folders.collect::<Option<Vec<String>>>()
        });
        match folders {
            Some(folders) => NeverList::Known(folders),
            None => NeverList::Unread(value),
        }
    }

    pub fn is_known(&self) -> bool {
        matches!(self, NeverList::Known(_))
    }
}

impl AiSettings {
    /// AI is on, and the folders that are never sent are known: a key may be read, and something may go.
    pub fn may_go(&self) -> bool {
        self.on && self.never.is_known()
    }

    /// AI can be used: what belongs to it shows. There is likely a key for the service, and the desk says so
    /// when there is none after all.
    pub fn is_ready(&self) -> bool {
        self.may_go() && self.has_key(self.service)
    }

    /// There is likely a key for `service`.
    pub fn has_key(&self, service: Service) -> bool {
        self.keyed.contains(&service) || self.this_run.contains(&service)
    }

    /// A key of `service` was given, and this became of it. One from before that the store did not let go
    /// stays in sight, so that it can be forgotten.
    pub fn key_kept(&mut self, service: Service, given: Given) {
        self.key_gone(service);
        if given.kept == Kept::Stored || given.old_stays {
            self.keyed.push(service);
        }
        if matches!(given.kept, Kept::ThisRun | Kept::NotStored) {
            self.this_run.push(service);
        }
    }

    /// There is no key of `service` any more, or there never was one on this computer.
    pub fn key_gone(&mut self, service: Service) {
        self.keyed.retain(|other| *other != service);
        self.this_run.retain(|other| *other != service);
    }

    /// AI is switched off: the keys of this run are forgotten, and those in the store stay.
    pub fn switch_off(&mut self) {
        self.on = false;
        self.this_run.clear();
    }

    /// The person has read what becomes of what they type when it goes to `to`. It is told again for a key
    /// that is not paid for: there it may be read by people.
    pub fn is_told(&self, to: To) -> bool {
        self.told.contains(&mark(to))
    }

    /// They have read it now, and it went.
    pub fn tell(&mut self, to: To) {
        if !self.is_told(to) {
            self.told.push(mark(to));
        }
    }

    /// Nothing of it is for the file.
    pub(super) fn is_empty(&self) -> bool {
        Table::from(self.clone()).is_empty()
    }
}

/// How `told` names what was read: `claude:sentence`, `gemini-free:sentence`.
fn mark(to: To) -> String {
    let free = if to.is_free { "-free" } else { "" };
    format!("{}{free}:sentence", to.service.id())
}

/// Whether a key is in `value`, or something that looks like one.
fn has_a_key(value: &Value) -> bool {
    match value {
        Value::String(text) => text.split_whitespace().any(|word| {
            word.len() >= SHORTEST_KEY && looks_like(&Secret::new(word.to_owned())).is_some()
        }),
        Value::Array(list) => list.iter().any(has_a_key),
        Value::Table(table) => table.values().any(has_a_key),
        _ => false,
    }
}

/// Takes the value of `key` out of `table`. `None`: it is not there, or this version cannot read it.
fn take<T: DeserializeOwned>(table: &mut Table, key: &str) -> Option<T> {
    table.remove(key)?.try_into().ok()
}

/// The values of the list of `key` in `table` that can be read, each once.
fn take_list<T: DeserializeOwned + PartialEq>(table: &mut Table, key: &str) -> Vec<T> {
    let mut list = Vec::new();
    for value in take::<Vec<Value>>(table, key).unwrap_or_default() {
        if let Ok(value) = value.try_into::<T>()
            && !list.contains(&value)
        {
            list.push(value);
        }
    }
    list
}

impl From<Table> for AiSettings {
    fn from(mut table: Table) -> AiSettings {
        // First, as it is never left out for what is in it.
        let never = table
            .remove("never")
            .map_or_else(NeverList::default, NeverList::read);
        // Before the keys go: one in this line says as little which service was chosen as any other text.
        let has_service = table.contains_key("service");
        table.retain(|_, value| !has_a_key(value));
        let service = take(&mut table, "service");
        // Another service than the one that was chosen is not asked in its place.
        let is_clear = never.is_known() && service.is_some() == has_service;
        AiSettings {
            on: take(&mut table, "on").unwrap_or(false) && is_clear,
            service: service.unwrap_or(Service::Claude),
            grade: take(&mut table, "grade").unwrap_or_default(),
            never,
            told: take_list(&mut table, "told"),
            keyed: take_list(&mut table, "keyed"),
            this_run: Vec::new(),
            language: take(&mut table, "language").unwrap_or_default(),
            extra: table,
        }
    }
}

impl From<AiSettings> for Table {
    /// Only what is not as it is at first.
    fn from(settings: AiSettings) -> Table {
        let first = AiSettings::default();
        let mut table = settings.extra;
        let mut put = |key: &str, is_first: bool, value: Result<Value, toml::ser::Error>| {
            if let (false, Ok(value)) = (is_first, value) {
                table.insert(key.to_owned(), value);
            }
        };
        put("on", !settings.on, Ok(Value::Boolean(settings.on)));
        put(
            "service",
            settings.service == first.service,
            Value::try_from(settings.service),
        );
        put(
            "grade",
            settings.grade == first.grade,
            Value::try_from(settings.grade),
        );
        let is_empty = settings.never == first.never;
        let never = match settings.never {
            NeverList::Known(folders) => Value::try_from(folders),
            NeverList::Unread(value) => Ok(value),
        };
        put("never", is_empty, never);
        put(
            "told",
            settings.told.is_empty(),
            Value::try_from(settings.told),
        );
        put(
            "keyed",
            settings.keyed.is_empty(),
            Value::try_from(settings.keyed),
        );
        put(
            "language",
            settings.language.is_empty(),
            Ok(Value::String(settings.language)),
        );
        table
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::path::Path;

    use rf_core::VPath;

    use super::*;
    use crate::settings::{FILE_NAME, Settings, load};

    const KEY: &str = "sk-ant-api03-0123456789abcdefghijklmnop";

    /// A folder of `dir`, as the file has it.
    fn folder(dir: &Path, name: &str) -> String {
        VPath::local(dir.join(name)).expect("a path").to_uri()
    }

    /// Something in every value, one of a newer version among them.
    pub(in crate::settings) fn full(dir: &Path) -> AiSettings {
        AiSettings {
            on: true,
            service: Service::Gemini,
            grade: Grade::Cheap,
            never: NeverList::Known(vec![folder(dir, "학생"), folder(dir, "a\"b")]),
            told: vec!["claude:sentence".to_owned()],
            keyed: vec![Service::Claude, Service::Gemini],
            this_run: Vec::new(),
            language: "vi".to_owned(),
            extra: Table::from_iter([("later".to_owned(), Value::Integer(3))]),
        }
    }

    /// The settings that `text` gives as the file.
    fn read(text: &str) -> AiSettings {
        let dir = tempfile::tempdir().expect("a folder");
        std::fs::write(dir.path().join(FILE_NAME), text).expect("written");
        let loaded = load(dir.path());
        assert_eq!(loaded.backup, None, "{text}");
        loaded.settings.ai
    }

    /// The file of `ai`, without what it says of other things.
    fn written(ai: &AiSettings) -> String {
        let settings = Settings {
            ai: ai.clone(),
            ..Settings::default()
        };
        let text = settings.to_text().expect("text");
        text.find("[ai").map_or("", |at| &text[at..]).to_owned()
    }

    fn to(service: Service, is_free: bool) -> To {
        To {
            service,
            grade: Grade::Cheap,
            spare: false,
            is_free,
        }
    }

    #[test]
    fn ai_is_off_at_first() {
        let ai = AiSettings::default();
        assert!(!ai.on && !ai.may_go() && !ai.is_ready());
        assert_eq!(ai.never, NeverList::Known(Vec::new()));
        assert_eq!(written(&ai), "", "nothing was chosen");
        assert_eq!(read(""), ai);
        assert_eq!(read("[ai]\n"), ai);
        assert_eq!(read("ai = 7\n"), ai);
        // A key is not enough, and neither is the switch.
        for text in ["keyed = [\"claude\"]\n", "on = true\n"] {
            assert!(!read(&format!("[ai]\n{text}")).is_ready(), "{text}");
        }
        // The key of another service does not count.
        let ai = read("[ai]\non = true\nservice = \"chatgpt\"\nkeyed = [\"claude\"]\n");
        assert!(ai.may_go() && !ai.is_ready());
        assert!(read("[ai]\non = true\nkeyed = [\"claude\"]\n").is_ready());
    }

    #[test]
    fn ai_settings_read_back() {
        let dir = tempfile::tempdir().expect("a folder");
        let ai = full(dir.path());
        let settings = Settings {
            ai: ai.clone(),
            ..Settings::default()
        };
        settings.save(dir.path()).expect("saved");
        assert_eq!(load(dir.path()).settings.ai, ai);
        let text = written(&ai);
        for line in [
            "on = true\n",
            "service = \"gemini\"\n",
            "grade = \"cheap\"\n",
            "keyed = [\"claude\", \"gemini\"]\n",
            "later = 3\n",
        ] {
            assert!(text.contains(line), "{text}");
        }
        // A value that this version does not know costs itself alone.
        let text = "[ai]\non = true\ngrade = \"moon\"\ntold = 7\nlanguage = [1]\n\
                    keyed = [\"claude\", \"another\", 3, \"claude\"]\n\n[ai.more]\nunit = 3\n";
        let ai = read(text);
        assert!(ai.is_ready());
        assert_eq!(ai.grade, Grade::Good);
        assert_eq!(ai.keyed, [Service::Claude]);
        assert!(ai.told.is_empty() && ai.language.is_empty());
        assert_eq!(read(&written(&ai)), ai);
        assert!(written(&ai).contains("[ai.more]\nunit = 3\n"));
    }

    /// What was for one company does not go to another that this version happens to know.
    #[test]
    fn a_service_it_does_not_know_turns_ai_off() {
        // The last two are keys, which somebody wrote into the wrong line.
        let keys = ["sk-proj-abcdefghijklmnop", KEY].map(|key| format!("\"{key}\""));
        for service in ["\"another\"", "3", "[\"claude\"]", &keys[0], &keys[1]] {
            let text = format!("[ai]\non = true\nkeyed = [\"claude\"]\nservice = {service}\n");
            let ai = read(&text);
            assert!(!ai.on && !ai.is_ready(), "{service}");
            assert!(!read(&written(&ai)).on, "{service}");
            assert!(!written(&ai).contains("sk-"), "{service}");
        }
    }

    #[test]
    fn a_key_typed_into_the_file_is_not_taken() {
        for line in [
            format!("key = \"{KEY}\""),
            format!("claude = {{ key = \"{KEY}\" }}"),
            format!("language = \"{KEY}\""),
            format!("told = [\"claude:sentence\", \"{KEY}\"]"),
            format!("keys = [\"Bearer {KEY}\"]"),
        ] {
            let ai = read(&format!("[ai]\non = true\nlater = 3\n{line}\n"));
            assert!(ai.on && !ai.is_ready(), "{line}");
            assert!(!format!("{ai:?}").contains("sk-ant"), "{line}");
            let text = written(&ai);
            assert!(!text.contains("sk-ant"), "{text}");
            assert!(text.contains("later = 3"), "{text}");
        }
        // A word that only begins like one stays.
        let ai = read("[ai]\nvoice = \"sk-SK\"\n");
        assert!(written(&ai).contains("voice = \"sk-SK\""));
    }

    #[test]
    fn a_list_that_cannot_be_read_turns_ai_off_and_is_kept() {
        let dir = tempfile::tempdir().expect("a folder");
        let good = Value::String(folder(dir.path(), "학생")).to_string();
        let start = "[ai]\non = true\nkeyed = [\"claude\"]\n";
        for never in [
            good.clone(),
            "7".to_owned(),
            format!("[{good}, 7]"),
            format!("[{good}, \"\"]"),
            format!("[{good}, \"학생\"]"),
            format!("[{good}, \"~/학생\"]"),
            format!("[{good}, \"shell://thispc\"]"),
            format!("{{ folders = [{good}] }}"),
        ] {
            let ai = read(&format!("{start}never = {never}\n"));
            assert!(!ai.never.is_known(), "{never}");
            assert!(!ai.on && !ai.may_go() && !ai.is_ready(), "{never}");
            // The switch alone does not do: the list has to be made again.
            let mut on = ai.clone();
            on.on = true;
            assert!(!on.may_go() && !on.is_ready(), "{never}");
            // Nothing of it is lost, however often it is written.
            let again = read(&written(&read(&written(&on))));
            assert_eq!(again.never, ai.never, "{never}");
        }
        let ai = read(&format!("{start}never = [{good}]\n"));
        assert_eq!(ai.never, NeverList::Known(vec![folder(dir.path(), "학생")]));
        assert!(ai.is_ready());
    }

    /// Linux, a portable copy, and who does not want it stored.
    #[test]
    fn a_key_of_this_run_is_not_told_to_the_file() {
        let mut ai = AiSettings {
            on: true,
            ..AiSettings::default()
        };
        let given = |kept| Given {
            kept,
            old_stays: false,
        };
        for kept in [Kept::ThisRun, Kept::NotStored] {
            ai.key_kept(Service::Claude, given(kept));
            assert!(ai.is_ready(), "{kept:?}");
            assert_eq!(written(&ai), "[ai]\non = true\n", "{kept:?}");
        }
        ai.key_kept(Service::Claude, given(Kept::Stored));
        assert!(written(&ai).contains("keyed = [\"claude\"]"));
        // A key for this run takes the place of the one in the store.
        ai.key_kept(Service::Claude, given(Kept::ThisRun));
        assert_eq!(written(&ai), "[ai]\non = true\n");
        ai.key_kept(Service::Claude, given(Kept::Nowhere));
        assert!(!ai.has_key(Service::Claude));

        ai.key_kept(Service::Claude, given(Kept::ThisRun));
        ai.key_kept(Service::Gemini, given(Kept::Stored));
        ai.switch_off();
        assert!(!ai.on && !ai.has_key(Service::Claude));
        assert!(ai.has_key(Service::Gemini), "the store has it still");
        ai.key_gone(Service::Gemini);
        assert_eq!(written(&ai), "");
    }

    /// Otherwise the next start would say that there is no key, and offer no way to forget it.
    #[test]
    fn an_old_key_that_is_stored_still_is_not_lost_from_sight() {
        for kept in [Kept::ThisRun, Kept::NotStored, Kept::Nowhere] {
            for keyed in [vec![Service::Claude], Vec::new()] {
                let mut ai = AiSettings {
                    on: true,
                    keyed,
                    ..AiSettings::default()
                };
                let old_stays = true;
                ai.key_kept(Service::Claude, Given { kept, old_stays });
                assert_eq!(read(&written(&ai)).keyed, [Service::Claude], "{kept:?}");
                let is_of_this_run = ai.this_run.contains(&Service::Claude);
                assert_eq!(is_of_this_run, kept != Kept::Nowhere, "{kept:?}");
                // It can be forgotten as any other.
                ai.key_gone(Service::Claude);
                assert!(!ai.has_key(Service::Claude), "{kept:?}");
            }
        }
    }

    #[test]
    fn what_was_told_counts_for_one_service_and_one_kind_of_key() {
        let mut ai = AiSettings::default();
        let (paid, free) = (to(Service::Gemini, false), to(Service::Gemini, true));
        assert!(!ai.is_told(paid));
        ai.tell(paid);
        ai.tell(paid);
        assert!(ai.is_told(paid) && !ai.is_told(free));
        ai.tell(free);
        assert!(ai.is_told(free) && !ai.is_told(to(Service::Claude, false)));
        assert_eq!(ai.told, ["gemini:sentence", "gemini-free:sentence"]);
        assert_eq!(read(&written(&ai)).told, ai.told);
    }
}
