//! A key as it is typed or pasted.

use rf_core::Secret;

use crate::Service;

/// The longest key, in bytes. The longest known ones have 165.
const LONGEST: usize = 512;

/// Why a text is no key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadKeyText {
    Empty,
    /// It has a letter that no key has: a blank or a line break inside, a quote, or one that is not ASCII.
    Odd,
    TooLong,
    /// A key for managing an organization. It cannot ask, and can do much that nobody wants of it here.
    Admin,
}

/// Whether `letter` can be in a key. A line break would begin a line of its own in the configuration of
/// curl, where the key is written, and a quote or a `\` would end the text that it stands in.
fn is_of_a_key(letter: u8) -> bool {
    letter.is_ascii_graphic() && letter != b'"' && letter != b'\\'
}

/// The key in what was typed or pasted. Nothing is asked of its length or of how it begins: the services
/// change both.
pub fn key_from(typed: &str) -> Result<Secret, BadKeyText> {
    let key = typed.trim();
    if key.is_empty() {
        Err(BadKeyText::Empty)
    } else if key.len() > LONGEST {
        Err(BadKeyText::TooLong)
    } else if !key.bytes().all(is_of_a_key) {
        Err(BadKeyText::Odd)
    } else if key.starts_with("sk-admin-") || key.starts_with("sk-ant-admin") {
        Err(BadKeyText::Admin)
    } else {
        Ok(Secret::new(key.to_owned()))
    }
}

/// The service whose keys look like this one. Only ever a hint: none of them says what its keys look like.
pub fn looks_like(key: &Secret) -> Option<Service> {
    let key = key.expose();
    if key.starts_with("sk-ant-") {
        Some(Service::Claude)
    } else if key.starts_with("sk-") {
        Some(Service::ChatGpt)
    } else if key.starts_with("AIza") || key.starts_with("AQ.") {
        Some(Service::Gemini)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn why(typed: &str) -> Option<BadKeyText> {
        key_from(typed).err()
    }

    #[test]
    fn a_key_is_taken_without_the_blanks_around_it() {
        for typed in [
            "sk-ant-api03-AbC_123",
            "  sk-ant-api03-AbC_123\r\n",
            "\tsk-ant-api03-AbC_123\u{3000}",
        ] {
            assert_eq!(
                key_from(typed).expect("a key").expose(),
                "sk-ant-api03-AbC_123"
            );
        }
        // Nothing is asked of how it begins or how long it is: the services change both.
        assert_eq!(why("AQ.Ab8x"), None);
        assert_eq!(why("k"), None);
        assert_eq!(why(&"k".repeat(512)), None);
    }

    /// A line break would begin a line of its own in the configuration of curl, and with it another
    /// address; a quote would end the text that it stands in.
    #[test]
    fn a_key_with_a_line_break_is_refused() {
        for odd in [
            "sk-1\nurl = http://127.0.0.1/",
            "sk-1\rurl",
            "sk-1\"",
            "sk-1\\",
            "sk 1",
            "sk-1\0",
            "sk-1\u{7f}",
            "sk-가",
            "sk-\u{200b}1",
            "sk-\u{ff11}",
        ] {
            assert_eq!(why(odd), Some(BadKeyText::Odd), "{odd:?}");
        }
        assert_eq!(why(""), Some(BadKeyText::Empty));
        assert_eq!(why(" \r\n"), Some(BadKeyText::Empty));
        assert_eq!(why(&"k".repeat(513)), Some(BadKeyText::TooLong));
    }

    #[test]
    fn an_admin_key_is_refused() {
        assert_eq!(why("sk-admin-0123"), Some(BadKeyText::Admin));
        assert_eq!(why(" sk-ant-admin01-0123 "), Some(BadKeyText::Admin));
    }

    #[test]
    fn a_key_of_another_company_is_told() {
        let of = |key: &str| looks_like(&Secret::new(key.to_owned()));
        assert_eq!(of("sk-ant-api03-0123"), Some(Service::Claude));
        assert_eq!(of("sk-proj-0123"), Some(Service::ChatGpt));
        assert_eq!(of("sk-0123"), Some(Service::ChatGpt));
        assert_eq!(of("AIzaSy0123"), Some(Service::Gemini));
        assert_eq!(of("AQ.Ab0123"), Some(Service::Gemini));
        assert_eq!(of("0123"), None);
        assert_eq!(of("aiza"), None);
    }
}
