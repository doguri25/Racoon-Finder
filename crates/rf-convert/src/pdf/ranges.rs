//! Lists of pages as people write them: `1-3, 5`.

use crate::{NotMade, is_page_range};

/// The most pages that are taken: someone may ask for the same ones again and again.
const MOST: usize = 100_000;
/// The longest list that goes into a name.
const LONGEST: usize = 40;

/// Pages of a file, in the order they were asked for.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Ranges {
    /// Counted from zero.
    pub pages: Vec<usize>,
    /// How the list is called in a name: `1-3,5`.
    pub label: String,
}

/// The pages that `text` lists, of a file that has `count` of them. Those from a higher number down to
/// a lower one come in that order. [`NotMade::Nothing`] when it is no such list, or lists a page that
/// is not there.
pub(super) fn read(text: &str, count: usize) -> Result<Ranges, NotMade> {
    let mut pages = Vec::new();
    let mut label = String::new();
    for part in text.split(',') {
        let part = part.trim();
        // A comma too many asks for nothing.
        if part.is_empty() {
            continue;
        }
        let mut ends = part.split(is_page_range).map(|end| number(end, count));
        let first = ends.next().flatten().ok_or(NotMade::Nothing)?;
        let last = match ends.next() {
            Some(last) => last.ok_or(NotMade::Nothing)?,
            None => first,
        };
        if ends.next().is_some() {
            return Err(NotMade::Nothing);
        }
        if first <= last {
            pages.extend(first - 1..last);
        } else {
            pages.extend((last - 1..first).rev());
        }
        if pages.len() > MOST {
            return Err(NotMade::TooLarge);
        }
        put(&mut label, first, last);
    }
    if pages.is_empty() {
        return Err(NotMade::Nothing);
    }
    Ok(Ranges { pages, label })
}

fn number(text: &str, count: usize) -> Option<usize> {
    let text = text.trim();
    // `parse` would take a plus sign too.
    let digits = text.bytes().all(|byte| byte.is_ascii_digit());
    let number = text.parse().ok().filter(|_| digits)?;
    (1..=count).contains(&number).then_some(number)
}

fn put(label: &mut String, first: usize, last: usize) {
    if label.ends_with('…') {
        return;
    }
    let range = if first == last {
        first.to_string()
    } else {
        format!("{first}-{last}")
    };
    if label.len() + range.len() >= LONGEST {
        label.push('…');
        return;
    }
    if !label.is_empty() {
        label.push(',');
    }
    label.push_str(&range);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pages(text: &str, count: usize) -> Result<Vec<usize>, NotMade> {
        read(text, count).map(|ranges| ranges.pages)
    }

    #[test]
    fn a_list_gives_its_pages_in_the_order_it_is_written_in() {
        assert_eq!(pages("1-3, 5", 9), Ok(vec![0, 1, 2, 4]));
        assert_eq!(pages("5,1 - 3", 9), Ok(vec![4, 0, 1, 2]));
        assert_eq!(pages(" 7 ", 9), Ok(vec![6]));
        assert_eq!(pages("4-2", 9), Ok(vec![3, 2, 1]));
        assert_eq!(pages("2,2,1-2", 2), Ok(vec![1, 1, 0, 1]));
        assert_eq!(pages("1,,2,", 2), Ok(vec![0, 1]));
        assert_eq!(pages("1~2, 3–4", 4), Ok(vec![0, 1, 2, 3]));
    }

    #[test]
    fn what_is_no_page_of_the_file_is_nothing() {
        for text in [
            "",
            " ",
            ",",
            "0",
            "0-2",
            "10",
            "8-10",
            "10-8",
            "1-99999999999999999999",
            "a",
            "1-",
            "-1",
            "1-2-3",
            "1 2",
            "+1",
            "1.5",
        ] {
            assert_eq!(pages(text, 9), Err(NotMade::Nothing), "{text:?}");
        }
        assert_eq!(pages("1", 0), Err(NotMade::Nothing));
    }

    #[test]
    fn no_more_pages_are_listed_than_may_be() {
        let again = "1-50000,".repeat(3);
        assert_eq!(pages(&again, 50_000), Err(NotMade::TooLarge));
    }

    #[test]
    fn a_label_is_short_and_may_stand_in_a_name() {
        let label = |text: &str| read(text, 999).expect("a list").label;
        assert_eq!(label(" 1 ~ 3 , 5"), "1-3,5");
        assert_eq!(label("9-7, 2-2"), "9-7,2");
        let long = label(&"100-200,".repeat(20));
        assert_eq!(long, "100-200,100-200,100-200,100-200,100-200…");
        // Not a shorter one after those that had no room.
        let long = label(&format!("{}1", "100-200,".repeat(20)));
        assert!(long.ends_with("200…"), "{long}");
    }
}
