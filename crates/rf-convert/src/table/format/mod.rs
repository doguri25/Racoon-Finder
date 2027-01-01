//! How a workbook shows its numbers: `#,##0.00`, `yyyy-mm-dd`, `0%`.
//!
//! A number in a file is bare, and what its cell shows comes of the format. What a format asks for that
//! is not known here shows the number itself: nothing is lost then.

mod date;
mod digits;
mod parse;

use digits::Digits;
use parse::Token;

/// The format of a cell.
#[derive(Debug, Default)]
pub(super) struct Format {
    /// For what is above nothing, below and nothing itself, or as each says.
    sections: Vec<Section>,
    /// A cell with a text shows nothing: `;;;`, with which somebody hides what is in it.
    pub hides_texts: bool,
}

#[derive(Debug)]
struct Section {
    only: Option<Only>,
    kind: Kind,
    tokens: Vec<Token>,
    /// Whether it is in Korean, whatever the system is.
    is_korean: bool,
}

/// The numbers that a section is for: `[>=100]`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Only {
    how: How,
    than: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Less,
    LessOrSame,
    Same,
    Other,
    MoreOrSame,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The number as it is, and what is written around it.
    Plain,
    Number,
    Date,
    /// Something that is not known here.
    Unknown,
}

impl Only {
    fn is_for(self, value: f64) -> bool {
        match self.how {
            How::Less => value < self.than,
            How::LessOrSame => value <= self.than,
            How::MoreOrSame => value >= self.than,
            How::More => value > self.than,
            #[allow(clippy::float_cmp, reason = "the number itself is meant")]
            How::Same => value == self.than,
            #[allow(clippy::float_cmp, reason = "the number itself is meant")]
            How::Other => value != self.than,
        }
    }
}

impl Format {
    pub fn of(code: &str) -> Format {
        parse::format(code)
    }

    /// The one with the number `id` that files do not write out, since every program has it.
    pub fn known(id: u32) -> Format {
        // Those of dates depend on the country of who looks. Here they are the same for all.
        let code = match id {
            1 => "0",
            2 => "0.00",
            3 => "#,##0",
            4 => "#,##0.00",
            5 | 6 | 37 | 38 => "#,##0;(#,##0)",
            7 | 8 | 39 | 40 => "#,##0.00;(#,##0.00)",
            9 => "0%",
            10 => "0.00%",
            11 => "0.00E+00",
            14 | 27 | 31 | 34..=36 | 50 | 52 | 53 | 55..=57 => "yyyy-mm-dd",
            15 => "d-mmm-yy",
            16 => "d-mmm",
            17 => "mmm-yy",
            18 => "h:mm AM/PM",
            19 => "h:mm:ss AM/PM",
            20 | 32 => "h:mm",
            21 | 33 => "h:mm:ss",
            22 => "yyyy-mm-dd h:mm",
            28 | 29 | 51 | 54 | 58 => "mm-dd",
            30 => "yy-mm-dd",
            41 | 42 => "#,##0;-#,##0;\"-\"",
            43 | 44 => "#,##0.00;-#,##0.00;\"-\"",
            45 => "mm:ss",
            46 => "[h]:mm:ss",
            47 => "mm:ss.0",
            48 => "##0.0E+0",
            _ => "General",
        };
        Format::of(code)
    }

    /// What a cell shows whose number is `value`. `later` says that the workbook counts its days from
    /// 1904.
    pub fn shown(&self, value: f64, later: bool) -> String {
        let Some((section, is_own)) = self.section(value) else {
            return digits::plain(value);
        };
        // The section for what is below nothing says by itself that it is.
        let sign = if value < 0.0 && !is_own { "-" } else { "" };
        match section.kind {
            Kind::Plain => {
                let mut shown = String::from(sign);
                for token in &section.tokens {
                    match token {
                        Token::Text(text) => shown.push_str(text),
                        Token::Whole | Token::Typed => {
                            shown.push_str(&digits::plain(value.abs()));
                        }
                        _ => {}
                    }
                }
                shown
            }
            Kind::Number => {
                let number = digits::formatted(&section.tokens, Digits::of(value.abs()));
                format!("{sign}{number}")
            }
            Kind::Date => {
                let shown = |value: f64, later: bool| {
                    date::formatted(&section.tokens, section.is_korean, value, later)
                };
                // What took less than no time is no part of the day it would be. Only workbooks that
                // count from 1904 show it.
                let shown = if later && value < 0.0 && !date::has_day(&section.tokens) {
                    shown(-value, false).map(|shown| format!("{sign}{shown}"))
                } else {
                    shown(value, later)
                };
                shown.unwrap_or_else(|| digits::plain(value))
            }
            Kind::Unknown => digits::plain(value),
        }
    }

    /// Whether `value` is shown as a day or a time.
    pub fn is_of_time(&self, value: f64) -> bool {
        let section = self.section(value);
        section.is_some_and(|(section, _)| section.kind == Kind::Date)
    }

    /// The section for `value`, and whether it is one for what is below nothing alone.
    fn section(&self, value: f64) -> Option<(&Section, bool)> {
        let sections = &self.sections;
        if sections.iter().any(|section| section.only.is_some()) {
            let is_for = |section: &&Section| section.only.is_none_or(|only| only.is_for(value));
            return sections.iter().find(is_for).map(|section| (section, false));
        }
        match (sections.len(), value) {
            (0, _) => None,
            (2.., value) if value < 0.0 => Some((&sections[1], true)),
            (3.., 0.0) => Some((&sections[2], false)),
            _ => Some((&sections[0], false)),
        }
    }
}
