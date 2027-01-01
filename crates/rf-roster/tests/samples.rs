//! Documents of a school as they come out of a reader, and what is found in each of them. They are invented,
//! with all names, numbers and addresses in them. The table in `samples/found.txt` is what was found and
//! hidden when somebody last looked at it: a change of a rule shows there, line by line.

use std::fmt::Write as _;

use rf_roster::Roster;
use rf_roster::paste::{Draft, NewPupil};
use rf_roster::personal::{Day, Finder, Hit, Kind, Layout};

/// Those whose name ends with `.cells.txt` are sheets.
const SAMPLES: [(&str, &str); 21] = [
    ("broken-lines.txt", include_str!("samples/broken-lines.txt")),
    ("budget.cells.txt", include_str!("samples/budget.cells.txt")),
    (
        "card-of-a-pupil.cells.txt",
        include_str!("samples/card-of-a-pupil.cells.txt"),
    ),
    (
        "counselling-parents.txt",
        include_str!("samples/counselling-parents.txt"),
    ),
    ("counselling.txt", include_str!("samples/counselling.txt")),
    (
        "health-record.cells.txt",
        include_str!("samples/health-record.cells.txt"),
    ),
    (
        "inventory.cells.txt",
        include_str!("samples/inventory.cells.txt"),
    ),
    ("lesson-plan.txt", include_str!("samples/lesson-plan.txt")),
    (
        "letter-after-school.txt",
        include_str!("samples/letter-after-school.txt"),
    ),
    (
        "letter-health.txt",
        include_str!("samples/letter-health.txt"),
    ),
    ("letter-lunch.txt", include_str!("samples/letter-lunch.txt")),
    (
        "letter-safety.txt",
        include_str!("samples/letter-safety.txt"),
    ),
    ("letter-trip.txt", include_str!("samples/letter-trip.txt")),
    (
        "list-class.cells.txt",
        include_str!("samples/list-class.cells.txt"),
    ),
    (
        "list-contacts.cells.txt",
        include_str!("samples/list-contacts.cells.txt"),
    ),
    (
        "list-hidden.cells.txt",
        include_str!("samples/list-hidden.cells.txt"),
    ),
    (
        "list-scores.cells.txt",
        include_str!("samples/list-scores.cells.txt"),
    ),
    (
        "official-contract.txt",
        include_str!("samples/official-contract.txt"),
    ),
    (
        "official-notice.txt",
        include_str!("samples/official-notice.txt"),
    ),
    (
        "official-request.txt",
        include_str!("samples/official-request.txt"),
    ),
    ("trip-abroad.txt", include_str!("samples/trip-abroad.txt")),
];

const FOUND: &str = include_str!("samples/found.txt");

fn finder() -> Finder {
    let pupils = [
        (1, "한별"),
        (2, "이바다"),
        (3, "최솔"),
        (7, "남궁하늘"),
        (9, "김민수"),
        (11, "이수"),
        (12, "정의"),
        (15, "김하늘"),
    ];
    let pupils = pupils.iter().map(|(number, name)| NewPupil {
        number: Some(*number),
        name: (*name).to_owned(),
        note: String::new(),
        left: false,
    });
    let mut roster = Roster::default();
    let class = Draft {
        name: "3-2".to_owned(),
        grade: Some(3),
        room: Some(2),
        pupils: pupils.collect(),
    };
    roster.add(class).expect("room for a class");
    let day = |year, month, day| Day { year, month, day };
    Finder::new(&roster, day(2100, 1, 1), day(2020, 10, 1))
}

/// A line for each hit: what it is, how sure it is and what stands there, with one sign for a line end and
/// one for the end of a cell.
fn lines(text: &str, hits: &[Hit]) -> Vec<String> {
    let line = hits.iter().map(|hit| {
        let value = text[hit.at.clone()].replace("\r\n", "\n");
        let value = value.replace('\n', "/").replace('\t', "|");
        let kind = match hit.kind {
            Kind::Name(_) => "Name".to_owned(),
            kind => format!("{kind:?}"),
        };
        format!("{kind} {:?} {value}", hit.grade)
    });
    line.map(|line| line.trim_end().to_owned()).collect()
}

/// What is found in a document, and what is hidden besides: those lines begin with a plus. What is found
/// and not hidden has a minus.
fn told(finder: &Finder, name: &str, text: &str) -> String {
    let heads = [text];
    let layout = if name.ends_with(".cells.txt") {
        Layout::Cells { heads: &heads }
    } else {
        Layout::Text
    };
    let found = lines(text, &finder.find(text, layout, &|| false));
    let hidden: Vec<Hit> = finder
        .to_hide(text)
        .into_iter()
        .map(|one| one.hit)
        .collect();
    let hidden = lines(text, &hidden);
    let mut told = format!("[{name}]\n");
    for line in &found {
        let is_hidden =
            hidden.contains(line) || line.starts_with("List") || line.starts_with("Sens");
        let sign = if is_hidden { " " } else { "-" };
        writeln!(told, "{sign} {line}").expect("a text takes all");
    }
    for line in hidden.iter().filter(|line| !found.contains(line)) {
        writeln!(told, "+ {line}").expect("a text takes all");
    }
    told
}

#[test]
fn the_same_is_found_in_the_documents_as_before() {
    let finder = finder();
    let told: Vec<String> = SAMPLES
        .iter()
        .map(|(name, text)| told(&finder, name, text))
        .collect();
    let told = told.join("\n");
    assert!(
        told == FOUND,
        "another table than samples/found.txt. When it is better, it goes there:\n{told}"
    );
}

#[test]
fn line_ends_of_another_system_change_nothing() {
    let finder = finder();
    for (name, text) in SAMPLES {
        let other = text.replace('\n', "\r\n");
        assert_eq!(told(&finder, name, &other), told(&finder, name, text));
    }
}
