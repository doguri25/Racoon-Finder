//! What the search window (찾기, PRD FIND-02) asks for: its fields as they are typed
//! ([`SearchForm`]), and what they mean ([`SearchForm::read`]), a [`Search`] a walk of folders
//! can run, or why it is none ([`SearchError`]).
//!
//! - A size is a number and a unit, `10 MB`, `1.5g` or `500` (bytes), 1024 apart as the 크기
//!   column counts, and both ends are part of the range.
//! - A date is a day (`2026-12-01`, `2026.12.1`, `20261201`), a month (`2026-12`) or a year
//!   (`2026`), 오늘 or 어제, or a while ago (`7일`, `2주`, `3개월`, `1년`; `7d` and `7 days` in every
//!   language). The first field takes its first day and the second its last, so `2026-12` in both
//!   is that month.
//! - Tags have a comma between them, and an item needs all of them. What the items wear is known
//!   without a look at the disk ([`Sought`]), so a search for a label or a tag walks no folder.

use std::sync::Arc;
use std::time::SystemTime;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};
use rf_core::{Attributes, Os};
use rf_preview::media::MediaKind;
use rf_search::{
    ContentPattern, Kinds, NamePattern, PatternError, PatternSyntax, Query, Scope, SizeRange,
    TimeBy, TimeRange,
};
use rf_vfs::VisibilityFilter;

use crate::format::style;
use crate::settings::FilterBy;
use crate::stickers::{BadTag, Label, Sticker, Tag, is_comma};
use crate::words;

/// The kinds of items the window offers (종류). A group of files is told by the extensions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchKind {
    #[default]
    All,
    Files,
    Folders,
    Documents,
    Pictures,
    Videos,
    Audio,
    Archives,
}

impl SearchKind {
    /// In the order the window shows them.
    pub const ALL: [SearchKind; 8] = [
        SearchKind::All,
        SearchKind::Files,
        SearchKind::Folders,
        SearchKind::Documents,
        SearchKind::Pictures,
        SearchKind::Videos,
        SearchKind::Audio,
        SearchKind::Archives,
    ];

    pub(crate) fn kinds(self) -> Kinds {
        match self {
            SearchKind::All => Kinds::All,
            SearchKind::Files => Kinds::Files,
            SearchKind::Folders => Kinds::Folders,
            SearchKind::Documents => Kinds::Extensions(&[
                "pdf", "txt", "md", "rtf", "csv", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
                "hwp", "hwpx", "odt", "ods", "odp", "epub",
            ]),
            SearchKind::Pictures => Kinds::Extensions(&rf_preview::PictureKind::EXTENSIONS),
            SearchKind::Videos => Kinds::Extensions(&MediaKind::VIDEOS),
            SearchKind::Audio => Kinds::Extensions(&MediaKind::SOUNDS),
            SearchKind::Archives => Kinds::Extensions(&[
                "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "zst", "tzst",
                "lz4", "cab", "iso", "alz", "egg",
            ]),
        }
    }
}

/// The label an item has to have to be found (라벨).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchLabel {
    /// It may have one or none.
    #[default]
    Any,
    /// It has one, whichever.
    Some,
    Is(Label),
}

impl SearchLabel {
    /// In the order the window shows them: one that may be any, and the seven labels.
    pub fn all() -> impl Iterator<Item = SearchLabel> {
        let labels = Label::ALL.into_iter().map(SearchLabel::Is);
        [SearchLabel::Any, SearchLabel::Some]
            .into_iter()
            .chain(labels)
    }

    fn is_met_by(self, label: Option<Label>) -> bool {
        match self {
            SearchLabel::Any => true,
            SearchLabel::Some => label.is_some(),
            SearchLabel::Is(wanted) => label == Some(wanted),
        }
    }
}

/// What an item has to wear to be found: it has the label, and all of the tags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sought {
    pub label: SearchLabel,
    pub tags: Vec<Tag>,
}

impl Sought {
    /// Whether what wears `sticker` is found.
    pub fn is_met_by(&self, sticker: &Sticker) -> bool {
        self.label.is_met_by(sticker.label)
            && self.tags.iter().all(|tag| sticker.tags.contains(tag))
    }
}

/// A field of the window that takes a text, by which the window numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SearchField {
    Name,
    Content,
    SizeMin,
    SizeMax,
    From,
    Until,
    Depth,
    Excluded,
    Tags,
}

impl SearchField {
    pub const ALL: [SearchField; 9] = [
        SearchField::Name,
        SearchField::Content,
        SearchField::SizeMin,
        SearchField::SizeMax,
        SearchField::From,
        SearchField::Until,
        SearchField::Depth,
        SearchField::Excluded,
        SearchField::Tags,
    ];
}

/// The fields and choices of the window, as they stand.
#[allow(
    clippy::struct_excessive_bools,
    reason = "the boxes of the window, each checked or not"
)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchForm {
    pub name: String,
    /// How the name is written, as the filter box takes its text (FIND-01).
    pub name_by: FilterBy,
    pub content: String,
    pub content_regex: bool,
    /// Case counts, in the name and in the content.
    pub match_case: bool,
    pub kind: SearchKind,
    pub size_min: String,
    pub size_max: String,
    /// The dates are those the items were made (만든 날짜), not changed (수정한 날짜).
    pub by_created: bool,
    pub from: String,
    pub until: String,
    pub readonly: bool,
    pub hidden: bool,
    pub system: bool,
    /// How many folders down to look: empty for all of them, 0 for the folder alone.
    pub depth: String,
    /// The names of the folders to leave out, wildcards with `;` between them.
    pub excluded: String,
    pub label: SearchLabel,
    /// The tags an item needs, with commas between them.
    pub tags: String,
}

/// Why the fields ask for nothing a search can look for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The text of the field is no pattern.
    Pattern(SearchField, PatternError),
    /// The text of the field is no size.
    Size(SearchField),
    /// The least size is larger than the largest one.
    SizeOrder,
    /// The text of the field is no date.
    Date(SearchField),
    /// The first day is after the last one.
    DateOrder,
    Depth,
    /// One of the tags is longer than a tag can be.
    Tag,
    /// Folders, by what only a file has: a size, or what it holds.
    FolderAsFile,
    /// Nothing to look for: every field that says what is empty.
    Nothing,
}

impl SearchError {
    /// The fields it is about.
    pub fn fields(self) -> &'static [SearchField] {
        match self {
            SearchError::Pattern(field, _)
            | SearchError::Size(field)
            | SearchError::Date(field) => {
                let at = SearchField::ALL
                    .iter()
                    .position(|each| *each == field)
                    .unwrap_or_default();
                &SearchField::ALL[at..=at]
            }
            SearchError::SizeOrder => &[SearchField::SizeMin, SearchField::SizeMax],
            SearchError::DateOrder => &[SearchField::From, SearchField::Until],
            SearchError::Depth => &[SearchField::Depth],
            SearchError::Tag => &[SearchField::Tags],
            SearchError::FolderAsFile | SearchError::Nothing => &[],
        }
    }
}

/// A search the window asked for: its fields as they were, to change them later, and what they
/// meant then (오늘 stays that day).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    pub form: SearchForm,
    /// Without the places of what is `sought`: the loader, which has the labels, fills them in.
    pub query: Query,
    /// What the items have to wear; `None` for anything or nothing.
    pub sought: Option<Arc<Sought>>,
    /// How many folders down it looks ([`Scope::depth`]).
    pub depth: Option<u32>,
    pub excluded: Option<NamePattern>,
    /// The first and the last day of its dates.
    pub days: (Option<Date>, Option<Date>),
}

impl Search {
    /// Where the search looks, with the items `visibility` shows.
    pub(crate) fn scope(&self, visibility: VisibilityFilter) -> Scope {
        Scope {
            depth: self.depth,
            excluded: self.excluded.clone(),
            visibility: self.visibility(visibility),
        }
    }

    /// `visibility`, and the hidden or protected items besides when the search is for those.
    pub(crate) fn visibility(&self, visibility: VisibilityFilter) -> VisibilityFilter {
        let asks = |attribute| self.query.attributes.contains(attribute);
        let (hidden, system) = (asks(Attributes::HIDDEN), asks(Attributes::SYSTEM));
        VisibilityFilter {
            show_hidden: visibility.show_hidden || hidden || system,
            show_system: visibility.show_system || system,
        }
    }
}

impl SearchForm {
    /// The text of `field`.
    pub fn text(&self, field: SearchField) -> &str {
        match field {
            SearchField::Name => &self.name,
            SearchField::Content => &self.content,
            SearchField::SizeMin => &self.size_min,
            SearchField::SizeMax => &self.size_max,
            SearchField::From => &self.from,
            SearchField::Until => &self.until,
            SearchField::Depth => &self.depth,
            SearchField::Excluded => &self.excluded,
            SearchField::Tags => &self.tags,
        }
    }

    pub(crate) fn text_mut(&mut self, field: SearchField) -> &mut String {
        match field {
            SearchField::Name => &mut self.name,
            SearchField::Content => &mut self.content,
            SearchField::SizeMin => &mut self.size_min,
            SearchField::SizeMax => &mut self.size_max,
            SearchField::From => &mut self.from,
            SearchField::Until => &mut self.until,
            SearchField::Depth => &mut self.depth,
            SearchField::Excluded => &mut self.excluded,
            SearchField::Tags => &mut self.tags,
        }
    }

    /// What the fields ask for at `now`, whose day 오늘 is and whose time zone the days are in; or
    /// everything that is wrong with them, in the order of the fields.
    pub fn read(&self, now: &Zoned) -> Result<Search, Vec<SearchError>> {
        let mut errors = Vec::new();
        let mut query = Query {
            kinds: self.kind.kinds(),
            ..Query::default()
        };
        match NamePattern::new(
            &self.name,
            self.name_by.syntax(),
            !self.match_case,
            Os::CURRENT,
        ) {
            Ok(name) => query.name = name,
            Err(error) => errors.push(SearchError::Pattern(SearchField::Name, error)),
        }
        match ContentPattern::new(&self.content, self.content_regex, !self.match_case) {
            Ok(content) => query.content = content,
            Err(error) => errors.push(SearchError::Pattern(SearchField::Content, error)),
        }
        query.size = self.size(&mut errors);
        let days = self.days(now, &mut errors);
        query.time = TimeRange {
            // Which date says nothing without a day.
            by: if self.by_created && days != (None, None) {
                TimeBy::Created
            } else {
                TimeBy::Modified
            },
            from: days.0.and_then(|day| start_of(day, now)),
            until: days.1.and_then(|day| start_of(day.tomorrow().ok()?, now)),
        };
        for (chosen, attribute) in [
            (self.readonly, Attributes::READONLY),
            (self.hidden, Attributes::HIDDEN),
            (self.system, Attributes::SYSTEM),
        ] {
            if chosen {
                query.attributes |= attribute;
            }
        }
        let depth = match self.depth.trim() {
            "" => None,
            text => {
                let depth = text.parse().ok();
                if depth.is_none() {
                    errors.push(SearchError::Depth);
                }
                depth
            }
        };
        let excluded =
            match NamePattern::new(&self.excluded, PatternSyntax::Wildcard, true, Os::CURRENT) {
                Ok(excluded) => excluded,
                Err(error) => {
                    errors.push(SearchError::Pattern(SearchField::Excluded, error));
                    None
                }
            };
        let sought = self.sought(&mut errors);
        if errors.is_empty() {
            if query == Query::default() && sought.is_none() {
                errors.push(SearchError::Nothing);
            }
            if self.kind == SearchKind::Folders
                && (query.content.is_some() || query.size != SizeRange::default())
            {
                errors.push(SearchError::FolderAsFile);
            }
        }
        if errors.is_empty() {
            Ok(Search {
                form: self.clone(),
                query,
                sought: sought.map(Arc::new),
                depth,
                excluded,
                days,
            })
        } else {
            Err(errors)
        }
    }

    /// What the items have to wear. Between two commas, or after the last one, may be nothing.
    fn sought(&self, errors: &mut Vec<SearchError>) -> Option<Sought> {
        let mut tags: Vec<Tag> = Vec::new();
        for text in self.tags.split(is_comma) {
            match Tag::new(text) {
                Ok(tag) if !tags.contains(&tag) => tags.push(tag),
                Ok(_) | Err(BadTag::Empty) => {}
                Err(BadTag::TooLong) => {
                    errors.push(SearchError::Tag);
                    return None;
                }
            }
        }
        let label = self.label;
        (label != SearchLabel::Any || !tags.is_empty()).then_some(Sought { label, tags })
    }

    fn size(&self, errors: &mut Vec<SearchError>) -> SizeRange {
        let mut end = |field| match self.text(field).trim() {
            "" => None,
            text => {
                let size = read_size(text, 1);
                if size.is_none() {
                    errors.push(SearchError::Size(field));
                }
                size
            }
        };
        let (min, max) = (end(SearchField::SizeMin), end(SearchField::SizeMax));
        if min.zip(max).is_some_and(|(min, max)| min > max) {
            errors.push(SearchError::SizeOrder);
        }
        SizeRange { min, max }
    }

    fn days(&self, now: &Zoned, errors: &mut Vec<SearchError>) -> (Option<Date>, Option<Date>) {
        let mut end = |field| match self.text(field).trim() {
            "" => None,
            text => {
                let days = read_days(text, now.date());
                if days.is_none() {
                    errors.push(SearchError::Date(field));
                }
                days
            }
        };
        let from = end(SearchField::From).map(|(first, _)| first);
        let until = end(SearchField::Until).map(|(_, last)| last);
        if from.zip(until).is_some_and(|(from, until)| from > until) {
            errors.push(SearchError::DateOrder);
        }
        (from, until)
    }
}

/// The time now in `zone`, the user's, which a worker has looked up as the app started: that
/// reads the system's settings.
pub fn now(zone: &TimeZone) -> Zoned {
    Timestamp::now().to_zoned(zone.clone())
}

/// The moment `day` begins in the time zone of `now`.
fn start_of(day: Date, now: &Zoned) -> Option<SystemTime> {
    let start = day.to_zoned(now.time_zone().clone()).ok()?;
    Some(SystemTime::from(start.timestamp()))
}

/// The bytes `text` says: a number, `1.5` or `1,000` among them with the marks that the windows write
/// ([`crate::format::Style`]), and a unit in any case, with or
/// without a space between them; without one it counts units of `plain` bytes. `KB` is what the windows
/// write with that name, `KiB` always 1024 bytes.
pub fn read_size(text: &str, plain: u64) -> Option<u64> {
    let style = style();
    let (whole, part, unit) = style.read_number(text)?;
    let unit = unit.trim().to_lowercase();
    let kb = u128::from(style.thousand());
    let unit: u128 = match unit.as_str() {
        "" => plain.into(),
        "b" | "byte" | "bytes" => 1,
        "k" | "kb" => kb,
        "m" | "mb" => kb.pow(2),
        "g" | "gb" => kb.pow(3),
        "t" | "tb" => kb.pow(4),
        "kib" => 1 << 10,
        "mib" => 1 << 20,
        "gib" => 1 << 30,
        "tib" => 1 << 40,
        other if is_word(words::search_word_bytes(), other) => 1,
        _ => return None,
    };
    // Twelve digits tell a byte of a terabyte.
    let part = &part[..part.len().min(12)];
    if whole.is_empty() && part.is_empty() {
        return None;
    }
    let digits = |text: &str| {
        if text.is_empty() {
            Some(0)
        } else {
            text.parse::<u128>().ok()
        }
    };
    let scale = 10_u128.pow(u32::try_from(part.len()).ok()?);
    let bytes = digits(&whole)?
        .checked_mul(unit)?
        .checked_add(digits(part)? * unit / scale)?;
    u64::try_from(bytes).ok()
}

/// The years a date can be of: every system has a time for each.
const YEARS: std::ops::RangeInclusive<i16> = 1900..=9998;

/// The first and the last day `text` says, when today is `today`.
fn read_days(text: &str, today: Date) -> Option<(Date, Date)> {
    let text = text.trim().to_lowercase();
    if text == "today" || is_word(words::search_word_today(), &text) {
        return Some((today, today));
    }
    if text == "yesterday" || is_word(words::search_word_yesterday(), &text) {
        let day = today.yesterday().ok()?;
        return Some((day, day));
    }
    if let Some(day) = days_ago(&text, today) {
        return Some((day, day));
    }
    // The marks after the parts of a date (년, 월, 일) are separators like `-`, `.` and `/`.
    let mut plain = text;
    for mark in words::search_word_date_marks().split(',') {
        plain = plain.replace(mark.trim(), "-");
    }
    let known = |c: char| c.is_ascii_digit() || matches!(c, '-' | '.' | '/' | ' ');
    if !plain.chars().all(known) || !plain.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let parts: Vec<&str> = plain
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    let day = |year: &str, month: &str, day: &str| {
        let year: i16 = year.parse().ok().filter(|year| YEARS.contains(year))?;
        if month.len() > 2 || day.len() > 2 {
            return None;
        }
        Date::new(year, month.parse().ok()?, day.parse().ok()?).ok()
    };
    match parts.as_slice() {
        [all] if all.len() == 8 => {
            let day = day(&all[..4], &all[4..6], &all[6..])?;
            Some((day, day))
        }
        [year] if year.len() == 4 => Some((day(year, "1", "1")?, day(year, "12", "31")?)),
        [year, month] if year.len() == 4 => {
            let first = day(year, month, "1")?;
            Some((first, first.last_of_month()))
        }
        [year, month, each] if year.len() == 4 => {
            let day = day(year, month, each)?;
            Some((day, day))
        }
        _ => None,
    }
}

/// The day a while before `today` that `text` says: a number of days, weeks, months or years
/// (`7일`, `2 weeks`), with a word for "ago" after it or none.
fn days_ago(text: &str, today: Date) -> Option<Date> {
    let end = text.find(|c: char| !c.is_ascii_digit())?;
    let (number, unit) = text.split_at(end);
    // A longer number is a year (2026년), or no number of days anyone means.
    let number: i64 = number.parse().ok().filter(|number| *number < 1000)?;
    let unit = unit.trim();
    let unit = ["ago", words::search_word_ago()]
        .iter()
        .find_map(|ago| unit.strip_suffix(ago))
        .unwrap_or(unit)
        .trim();
    let span = Span::new();
    let span = match unit {
        "d" | "day" | "days" => span.try_days(number),
        "w" | "week" | "weeks" => span.try_weeks(number),
        "m" | "month" | "months" => span.try_months(number),
        "y" | "year" | "years" => span.try_years(number),
        unit if is_word(words::search_word_days(), unit) => span.try_days(number),
        unit if is_word(words::search_word_weeks(), unit) => span.try_weeks(number),
        unit if is_word(words::search_word_months(), unit) => span.try_months(number),
        unit if is_word(words::search_word_years(), unit) => span.try_years(number),
        _ => return None,
    };
    let day = today.checked_sub(span.ok()?).ok()?;
    YEARS.contains(&day.year()).then_some(day)
}

/// Whether `text` is one of `words`, a list with commas between them.
fn is_word(words: &str, text: &str) -> bool {
    words.split(',').any(|word| word.trim() == text)
}

#[cfg(test)]
mod tests {
    use rf_core::{Entry, EntryKind};

    use super::*;
    use crate::format::{Style, file_icon, use_style};
    use crate::settings::{FormatSettings, SizeStyle};
    use crate::stickers::LONGEST_TAG;
    use crate::stickers::tests::tag;

    /// Noon of 2026-12-22 (a Tuesday) in Seoul, which has no summer time.
    fn now() -> Zoned {
        "2026-12-22T12:00[Asia/Seoul]".parse().expect("a time")
    }

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).expect("a date")
    }

    fn named(name: &str) -> SearchForm {
        SearchForm {
            name: name.into(),
            ..SearchForm::default()
        }
    }

    fn errors(form: &SearchForm) -> Vec<SearchError> {
        form.read(&now()).expect_err("wrong fields")
    }

    #[test]
    fn a_size_is_a_number_and_a_unit() {
        for (text, bytes) in [
            ("500", Some(500)),
            ("0", Some(0)),
            ("500b", Some(500)),
            ("10 바이트", Some(10)),
            ("1,000", Some(1000)),
            ("12,345,678", Some(12_345_678)),
            ("1,024.5 KB", Some((1024 << 10) + 512)),
            // A comma that parts no thousands: 1.5 where it is a decimal point, and never 15.
            ("1,5 MB", None),
            ("1,50", None),
            ("1000,000", None),
            (",500", None),
            ("1,,000", None),
            ("1.5,000", None),
            ("10MB", Some(10 << 20)),
            ("10 mb", Some(10 << 20)),
            ("1.5 GB", Some(3 << 29)),
            (".5k", Some(512)),
            ("2t", Some(2 << 40)),
            ("1.", Some(1)),
            ("", None),
            (".", None),
            ("mb", None),
            ("-1", None),
            ("1.5.2 MB", None),
            ("10 mbps", None),
            ("99999999999 TB", None),
        ] {
            assert_eq!(read_size(text, 1), bytes, "{text}");
        }
        assert_eq!(read_size("1.5", 1 << 20), Some(3 << 19));
        assert_eq!(read_size("500 KB", 1 << 20), Some(500 << 10));
        // What the windows call a KB is one here too.
        let settings = FormatSettings {
            sizes: SizeStyle::Decimal,
            ..FormatSettings::default()
        };
        use_style(Style::new(settings, None));
        let read = ["500 KB", "1.5 GB", "2t", "500 KiB", "1 MiB"].map(|text| read_size(text, 1));
        let expected = [
            500_000,
            1_500_000_000,
            2_000_000_000_000,
            500 << 10,
            1 << 20,
        ];
        assert_eq!(read, expected.map(Some));
        // So are its marks: what would be another number elsewhere is none here.
        let german = rf_platform::Region {
            group: ".".to_owned(),
            groups: [3, 3],
            decimal: ",".to_owned(),
            ..rf_platform::Region::default()
        };
        // The default is what the system's own file manager counts, 1000 on macOS.
        let settings = FormatSettings {
            sizes: SizeStyle::Kb,
            ..FormatSettings::default()
        };
        use_style(Style::new(settings, Some(&german)));
        for (text, bytes) in [
            ("1,5 GB", Some(3 << 29)),
            ("1.500 TB", Some(1_500 << 40)),
            ("1.024,5 KB", Some((1024 << 10) + 512)),
            ("1.5 GB", None),
            ("1,500.5 KB", None),
            ("1,5,5", None),
        ] {
            assert_eq!(read_size(text, 1), bytes, "{text}");
        }
        use_style(Style::default());
    }

    #[test]
    fn a_date_is_a_day_a_month_a_year_or_a_while_ago() {
        let today = now().date();
        let one = |day: Date| Some((day, day));
        for (text, days) in [
            ("2026-12-01", one(date(2026, 12, 1))),
            ("2026.12.1", one(date(2026, 12, 1))),
            ("2026. 12. 1.", one(date(2026, 12, 1))),
            ("2026/2/28", one(date(2026, 2, 28))),
            ("20261201", one(date(2026, 12, 1))),
            ("2026년 12월 1일", one(date(2026, 12, 1))),
            ("2026-02", Some((date(2026, 2, 1), date(2026, 2, 28)))),
            ("2024년 2월", Some((date(2024, 2, 1), date(2024, 2, 29)))),
            ("2026", Some((date(2026, 1, 1), date(2026, 12, 31)))),
            ("2026년", Some((date(2026, 1, 1), date(2026, 12, 31)))),
            ("오늘", one(today)),
            ("Today", one(today)),
            ("어제", one(date(2026, 12, 21))),
            ("7일", one(date(2026, 12, 15))),
            ("7일 전", one(date(2026, 12, 15))),
            ("7d", one(date(2026, 12, 15))),
            ("2 weeks ago", one(date(2026, 12, 8))),
            ("3개월", one(date(2026, 9, 22))),
            ("1년", one(date(2025, 12, 22))),
            ("", None),
            ("2026-13-01", None),
            ("2026-02-30", None),
            ("2026-12-01-01", None),
            ("12-01", None),
            ("1500", None),
            ("9999", None),
            ("내일", None),
            ("7", None),
            ("2026-12-01 10:30", None),
        ] {
            assert_eq!(read_days(text, today), days, "{text}");
        }
    }

    #[test]
    fn the_days_of_a_range_are_whole_in_the_time_zone_of_the_user() {
        let form = SearchForm {
            from: "2026-12".into(),
            until: "2026-12".into(),
            by_created: true,
            ..SearchForm::default()
        };
        let search = form.read(&now()).expect("a month");
        let at = |text: &str| {
            let at: Timestamp = text.parse().expect("a time");
            Some(SystemTime::from(at))
        };
        assert_eq!(
            search.query.time,
            TimeRange {
                by: TimeBy::Created,
                from: at("2026-11-30T15:00Z"),
                until: at("2026-12-31T15:00Z"),
            }
        );
        assert_eq!(
            search.days,
            (Some(date(2026, 12, 1)), Some(date(2026, 12, 31)))
        );
    }

    #[test]
    fn each_wrong_field_is_told_with_its_reason() {
        let form = SearchForm {
            name: "[".into(),
            name_by: FilterBy::Regex,
            content: "(".into(),
            content_regex: true,
            size_min: "큰 것".into(),
            size_max: "10 MB".into(),
            from: "내일".into(),
            depth: "두 단계".into(),
            excluded: "a".repeat(rf_search::MAX_PATTERN_CHARS + 1),
            ..SearchForm::default()
        };
        assert_eq!(
            errors(&form),
            [
                SearchError::Pattern(SearchField::Name, PatternError::Invalid),
                SearchError::Pattern(SearchField::Content, PatternError::Invalid),
                SearchError::Size(SearchField::SizeMin),
                SearchError::Date(SearchField::From),
                SearchError::Depth,
                SearchError::Pattern(SearchField::Excluded, PatternError::TooLong),
            ]
        );
        assert_eq!(
            SearchError::Size(SearchField::SizeMin).fields(),
            [SearchField::SizeMin]
        );
        // Ends the wrong way round.
        let sizes = SearchForm {
            size_min: "2 KB".into(),
            size_max: "2047".into(),
            ..SearchForm::default()
        };
        assert_eq!(errors(&sizes), [SearchError::SizeOrder]);
        let days = SearchForm {
            from: "오늘".into(),
            until: "어제".into(),
            ..SearchForm::default()
        };
        assert_eq!(errors(&days), [SearchError::DateOrder]);
    }

    #[test]
    fn fields_that_say_nothing_to_look_for_are_no_search() {
        assert_eq!(errors(&SearchForm::default()), [SearchError::Nothing]);
        // Where to look, how to write a name and the case say nothing of what.
        let form = SearchForm {
            depth: "1".into(),
            excluded: "node_modules".into(),
            match_case: true,
            name_by: FilterBy::Regex,
            by_created: true,
            ..SearchForm::default()
        };
        assert_eq!(errors(&form), [SearchError::Nothing]);
        for form in [
            named("a"),
            SearchForm {
                kind: SearchKind::Files,
                ..SearchForm::default()
            },
            SearchForm {
                readonly: true,
                ..SearchForm::default()
            },
        ] {
            assert!(form.read(&now()).is_ok(), "{form:?}");
        }
    }

    fn worn(label: Option<Label>, tags: &[&str]) -> Sticker {
        Sticker {
            label,
            tags: tags.iter().map(|text| tag(text)).collect(),
        }
    }

    fn sought(form: &SearchForm) -> Sought {
        let search = form.read(&now()).expect("a search");
        assert_eq!(search.query, Query::default());
        Sought::clone(search.sought.as_deref().expect("something to wear"))
    }

    #[test]
    fn a_label_is_any_or_one_of_the_seven() {
        let red = worn(Some(Label::Red), &[]);
        let blue = worn(Some(Label::Blue), &["여행"]);
        let none = worn(None, &["여행"]);
        let found = |label| {
            let sought = sought(&SearchForm {
                label,
                ..SearchForm::default()
            });
            [&red, &blue, &none].map(|worn| sought.is_met_by(worn))
        };
        assert_eq!(found(SearchLabel::Is(Label::Red)), [true, false, false]);
        assert_eq!(found(SearchLabel::Some), [true, true, false]);
        let all: Vec<SearchLabel> = SearchLabel::all().collect();
        assert_eq!((all.len(), all[0]), (9, SearchLabel::default()));
        assert_eq!(all[8], SearchLabel::Is(Label::Gray));
    }

    #[test]
    fn all_the_tags_are_needed() {
        // As they are typed: with the mark before one, a wide comma, nothing between two, and one twice.
        let form = SearchForm {
            tags: " #여행,, 2026，Trip, trip ,".into(),
            ..SearchForm::default()
        };
        let wanted = sought(&form);
        assert_eq!(wanted.tags, ["여행", "2026", "trip"].map(tag));
        assert!(wanted.is_met_by(&worn(None, &["TRIP", "다른 것", "2026", "여행"])));
        assert!(wanted.is_met_by(&worn(Some(Label::Red), &["여행", "trip", "2026"])));
        assert!(!wanted.is_met_by(&worn(None, &["여행", "trip"])));
        assert!(!wanted.is_met_by(&worn(None, &["여행", "trip", "2026년"])));
        // The letters of some systems come in parts.
        let parts = worn(
            None,
            &["\u{110b}\u{1167}\u{1112}\u{1162}\u{11bc}", "trip", "2026"],
        );
        assert!(wanted.is_met_by(&parts));
        // The label besides.
        let both = sought(&SearchForm {
            label: SearchLabel::Is(Label::Red),
            ..form
        });
        assert!(both.is_met_by(&worn(Some(Label::Red), &["여행", "trip", "2026"])));
        assert!(!both.is_met_by(&worn(Some(Label::Blue), &["여행", "trip", "2026"])));
    }

    #[test]
    fn tags_that_are_none_ask_for_nothing() {
        for text in ["", " ", ",", " , #, ，"] {
            let form = SearchForm {
                tags: text.into(),
                ..SearchForm::default()
            };
            assert_eq!(errors(&form), [SearchError::Nothing], "{text}");
            let named = SearchForm {
                name: "보고".into(),
                ..form
            };
            assert_eq!(named.read(&now()).expect("a search").sought, None);
        }
        let long = SearchForm {
            tags: format!("a, {}", "가".repeat(LONGEST_TAG + 1)),
            depth: "x".into(),
            ..SearchForm::default()
        };
        assert_eq!(errors(&long), [SearchError::Depth, SearchError::Tag]);
        assert_eq!(SearchError::Tag.fields(), [SearchField::Tags]);
        let most = SearchForm {
            tags: "가".repeat(LONGEST_TAG),
            ..SearchForm::default()
        };
        assert_eq!(sought(&most).tags.len(), 1);
    }

    #[test]
    fn a_folder_has_no_size_and_no_content_to_look_for() {
        let folders = SearchForm {
            kind: SearchKind::Folders,
            ..named("보고")
        };
        assert!(folders.read(&now()).is_ok());
        for form in [
            SearchForm {
                size_min: "1 KB".into(),
                ..folders.clone()
            },
            SearchForm {
                content: "회의".into(),
                ..folders
            },
        ] {
            assert_eq!(errors(&form), [SearchError::FolderAsFile]);
        }
    }

    #[test]
    fn a_name_is_found_as_the_filter_box_finds_it() {
        let finds = |form: &SearchForm, name: &str| {
            let search = form.read(&now()).expect("a search");
            search
                .query
                .matches_entry(&Entry::new(name, EntryKind::File))
        };
        assert!(finds(&named("보고"), "3월 보고서.txt"));
        assert!(finds(&named("*.JPG"), "a.jpg"));
        assert!(!finds(&named("*.jpg"), "a.jpg.txt"));
        let case = SearchForm {
            match_case: true,
            ..named("*.JPG")
        };
        assert!(!finds(&case, "a.jpg"));
        let regex = SearchForm {
            name_by: FilterBy::Regex,
            ..named(r"^\d+$")
        };
        assert!(finds(&regex, "2026") && !finds(&regex, "2026a"));
    }

    #[test]
    fn a_search_for_hidden_items_shows_them() {
        let shown = VisibilityFilter::default();
        let search = |hidden, system| {
            SearchForm {
                hidden,
                system,
                ..named("a")
            }
            .read(&now())
            .expect("a search")
        };
        assert_eq!(search(false, false).visibility(shown), shown);
        assert_eq!(
            search(true, false).scope(shown).visibility,
            VisibilityFilter {
                show_hidden: true,
                show_system: false,
            }
        );
        // A protected item is hidden too.
        assert_eq!(
            search(false, true).visibility(shown),
            VisibilityFilter {
                show_hidden: true,
                show_system: true,
            }
        );
    }

    #[test]
    fn the_groups_of_files_agree_with_the_icons() {
        for (kind, icon) in [
            (SearchKind::Documents, "document"),
            (SearchKind::Pictures, "image"),
            (SearchKind::Videos, "video"),
            (SearchKind::Audio, "audio"),
            (SearchKind::Archives, "archive"),
        ] {
            let Kinds::Extensions(extensions) = kind.kinds() else {
                panic!("{kind:?} is a group of files");
            };
            for extension in extensions {
                let shown = file_icon(&Entry::new(format!("a.{extension}"), EntryKind::File));
                assert!(shown == icon || shown == "file", "{extension}: {shown}");
            }
        }
    }
}
