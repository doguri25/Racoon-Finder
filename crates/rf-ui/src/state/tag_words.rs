//! The tags that the search window offers while some are typed in their field: those in use that have what
//! stands after the last comma.
//!
//! An input method keeps the letters that are still composed to itself: with the Korean one that is the last
//! syllable of each word, always. They count as typed here, for two reasons. The tags that do not have them
//! would be offered until the next key. And a press of the pointer puts them into the text just before it
//! comes (`controller::composed`): what it is for must not change under it then.

use std::sync::Arc;

use super::tag_form::{MOST_OFFERS, typed};
use crate::stickers::{Tag, is_comma};

/// What a key or a click does with the tags that are offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfferKey {
    /// The one before or after the keyed one is keyed.
    Up,
    /// With none offered yet, this asks for them.
    Down,
    /// The one with this number takes the place of what is typed.
    Take(usize),
    /// None is offered until more is typed.
    Close,
}

/// The tags offered for the text of a field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagWords {
    /// The most used first.
    pub offers: Vec<Tag>,
    /// The one of them that is keyed.
    pub at: Option<usize>,
    /// The word that was followed last: the same one again changes nothing.
    word: String,
    /// The tags that are used anywhere, the most used first.
    used: Arc<[Tag]>,
}

/// What is before the last word of `text`, with its comma, and that word.
fn last_word(text: &str) -> (&str, &str) {
    let mut commas = text.char_indices().filter(|(_, c)| is_comma(*c));
    let start = commas
        .next_back()
        .map_or(0, |(at, comma)| at + comma.len_utf8());
    text.split_at(start)
}

/// What a word may have been meant as whose last letter is Korean, from the nearest on: its last consonant may
/// belong to the next syllable, or the syllable is not complete.
fn on_the_way(word: &str) -> Vec<String> {
    let mut chars = word.chars();
    let last = chars.next_back().map_or(0, u32::from);
    let before = chars.as_str();
    let is_syllable = ('\u{ac00}'..='\u{d7a3}').contains(&char::from_u32(last).unwrap_or_default());
    let is_letter = ('\u{3131}'..='\u{318e}').contains(&char::from_u32(last).unwrap_or_default());
    let mut meant = Vec::new();
    if is_syllable {
        // 28 syllables after one another differ in their last consonant, the first of which has none.
        let open = last - (last - 0xac00) % 28;
        let open = char::from_u32(open).filter(|_| open != last);
        meant.extend(open.map(|open| format!("{before}{open}")));
    }
    if is_syllable || is_letter {
        meant.push(before.to_owned());
    }
    meant
}

impl TagWords {
    /// `used`: the tags that are used anywhere, the most used first.
    pub(super) fn new(used: Arc<[Tag]>) -> TagWords {
        TagWords {
            used,
            ..TagWords::default()
        }
    }

    /// Others are used now. What is offered already stays as it is.
    pub(super) fn know(&mut self, used: Arc<[Tag]>) {
        self.used = used;
    }

    pub(crate) fn close(&mut self) {
        self.offers.clear();
        self.at = None;
    }

    /// None is offered for `text` until another word is typed.
    pub(crate) fn close_for(&mut self, text: &str) {
        self.close();
        last_word(text).1.clone_into(&mut self.word);
    }

    /// The text of the field was `before` and is `text` now.
    pub(crate) fn edited(&mut self, before: &str, text: &str) {
        if last_word(before).1 == last_word(text).1 {
            // Something before the last word has changed: that needs no words.
            self.close_for(text);
        } else {
            self.follow(text);
        }
    }

    /// `letters` are composed at the byte `at` of `text`, which is in the field; none when that is over.
    pub(crate) fn composed(&mut self, text: &str, letters: &str, at: usize) {
        let Some((before, after)) = text.split_at_checked(at) else {
            return;
        };
        let whole = format!("{before}{letters}{after}");
        if letters.is_empty() {
            self.follow(text);
        } else {
            self.edited(text, &whole);
        }
    }

    /// Offers what is for the last word of `text`, unless that is the one from before.
    fn follow(&mut self, text: &str) {
        let (_, word) = last_word(text);
        if word == self.word {
            return;
        }
        self.close_for(text);
        if !typed(word).is_empty() {
            self.offer(text);
        }
    }

    /// Offers what has the last word of `text`, but what `text` has already.
    fn offer(&mut self, text: &str) {
        let has = text.split(is_comma).filter_map(|one| Tag::new(one).ok());
        let has: Vec<Tag> = has.collect();
        let with = |word: &str| -> Vec<Tag> {
            let used = self.used.iter();
            let offers = used.filter(|tag| tag.has(word) && !has.contains(tag));
            offers.take(MOST_OFFERS).cloned().collect()
        };
        let word = last_word(text).1.trim();
        let mut offers = with(&typed(word));
        let is_tag = Tag::new(word).is_ok_and(|tag| self.used.contains(&tag));
        if offers.is_empty() && !is_tag {
            let meant = on_the_way(word);
            let meant = meant
                .iter()
                .map(|word| typed(word))
                .filter(|word| !word.is_empty());
            let found = meant
                .map(|word| with(&word))
                .find(|found| !found.is_empty());
            offers = found.unwrap_or_default();
        }
        self.offers = offers;
        self.at = None;
    }

    /// Does `key` while `text` is in the field. What the field has then, when that is another text.
    pub(crate) fn key(&mut self, key: OfferKey, text: &str) -> Option<String> {
        let count = self.offers.len();
        match key {
            OfferKey::Close => self.close(),
            OfferKey::Down if count == 0 => {
                self.close_for(text);
                self.offer(text);
                self.at = (!self.offers.is_empty()).then_some(0);
            }
            OfferKey::Down => {
                let next = self.at.map_or(0, |at| at + 1);
                self.at = (next < count).then_some(next);
            }
            OfferKey::Up => self.at = self.at.unwrap_or(count).checked_sub(1),
            OfferKey::Take(at) => {
                let tag = self.offers.get(at).cloned()?;
                let (before, _) = last_word(text);
                let space = if before.is_empty() { "" } else { " " };
                let text = format!("{before}{space}{}", tag.text());
                self.close_for(&text);
                return Some(text);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stickers::tests::tag;

    fn words() -> TagWords {
        let used = [
            "여행",
            "업무",
            "여행 2026",
            "여름 여행",
            "Trip",
            "집",
            "책",
            "꽃",
        ];
        TagWords::new(used.map(tag).into())
    }

    fn offered(words: &TagWords) -> Vec<&str> {
        words.offers.iter().map(Tag::text).collect()
    }

    #[test]
    fn what_has_the_word_after_the_last_comma_is_offered() {
        let mut words = words();
        words.edited("", "여");
        assert_eq!(offered(&words), ["여행", "여행 2026", "여름 여행"]);
        assert_eq!(words.at, None, "Enter searches for what is typed");
        // What is typed in full needs no offer.
        words.edited("여", "여행");
        assert_eq!(offered(&words), ["여행 2026", "여름 여행"]);
        words.edited("여행", "여행,");
        assert_eq!(offered(&words), [""; 0]);
        words.edited("여행, ", "여행, #업");
        assert_eq!(offered(&words), ["업무"]);
        // A tag that is asked for already is not offered again.
        words.edited("여행， ", "여행， 여");
        assert_eq!(offered(&words), ["여행 2026", "여름 여행"]);
        words.edited("", "TR");
        assert_eq!(offered(&words), ["Trip"]);
        words.edited("TR", "TRx");
        assert_eq!(offered(&words), [""; 0]);
    }

    #[test]
    fn a_change_before_the_last_word_offers_nothing() {
        let mut words = words();
        words.edited("", "여, 업");
        assert_eq!(offered(&words), ["업무"]);
        words.edited("여, 업", "여름, 업");
        assert_eq!(offered(&words), [""; 0]);
    }

    /// As the Korean input method composes 여행: each syllable is in the text once the next one begins.
    #[test]
    fn letters_that_are_composed_count_as_typed() {
        let mut words = words();
        let mut shows = Vec::new();
        for letters in ["ㅇ", "여", "옇"] {
            words.composed("", letters, 0);
            shows.push(words.offers.len());
        }
        assert_eq!(
            shows,
            [0, 3, 3],
            "its last consonant may be of the next one"
        );
        words.edited("", "여");
        for letters in ["ㅎ", "하", "해"] {
            words.composed("여", letters, "여".len());
            assert_eq!(
                offered(&words),
                ["여행", "여행 2026", "여름 여행"],
                "{letters}"
            );
        }
        words.composed("여", "행", "여".len());
        let offers = offered(&words).join("/");
        assert_eq!(offers, "여행 2026/여름 여행");
        // An arrow, or a press of the pointer, ends the syllable just before it: the same is offered, and what
        // is keyed stays when the field says later that nothing is composed.
        words.edited("여", "여행");
        assert_eq!(offered(&words).join("/"), offers);
        words.key(OfferKey::Down, "여행");
        words.composed("여행", "", "여행".len());
        assert_eq!((offered(&words).join("/"), words.at), (offers, Some(0)));
        // Given up: it is as before the letters.
        words.composed("여행", "ㅂ", "여행".len());
        words.composed("여행", "", "여행".len());
        assert_eq!(offered(&words), ["여행 2026", "여름 여행"]);
        // Closed, it stays so.
        words.key(OfferKey::Close, "여행");
        words.composed("여행", "", "여행".len());
        assert_eq!(offered(&words), [""; 0]);
        // Before the last word, and at no place of the text.
        words.edited("", "집, 업");
        words.composed("집, 업", "ㅂ", "집".len());
        assert_eq!(offered(&words), [""; 0]);
        words.composed("집, 업", "ㅂ", 1);
        words.composed("집, 업", "ㅂ", 99);
        assert_eq!(offered(&words), [""; 0]);
    }

    #[test]
    fn an_offer_takes_the_place_of_the_last_word() {
        let mut words = words();
        words.edited("", "여");
        assert_eq!(
            words.key(OfferKey::Take(1), "여").as_deref(),
            Some("여행 2026")
        );
        assert_eq!(offered(&words), [""; 0]);
        words.edited("집,", "집,업");
        assert_eq!(
            words.key(OfferKey::Take(0), "집,업").as_deref(),
            Some("집, 업무")
        );
        words.edited("집， ", "집， 업");
        assert_eq!(
            words.key(OfferKey::Take(0), "집， 업").as_deref(),
            Some("집， 업무")
        );
        assert_eq!(words.key(OfferKey::Take(0), "집"), None, "there is none");
    }

    #[test]
    fn the_arrows_choose_one_and_ask_for_them() {
        let mut words = words();
        words.edited("", "여");
        let mut press = |key| {
            assert_eq!(words.key(key, "여"), None);
            words.at
        };
        let down: Vec<_> = (0..4).map(|_| press(OfferKey::Down)).collect();
        assert_eq!(down, [Some(0), Some(1), Some(2), None]);
        let up: Vec<_> = (0..4).map(|_| press(OfferKey::Up)).collect();
        assert_eq!(up, [Some(2), Some(1), Some(0), None]);
        assert_eq!(press(OfferKey::Close), None);
        assert_eq!(offered(&words), [""; 0]);
        // Nothing is typed: the most used are offered, but those that are there.
        assert_eq!(words.key(OfferKey::Down, "여행, "), None);
        assert_eq!(
            offered(&words),
            ["업무", "여행 2026", "여름 여행", "Trip", "집"]
        );
        assert_eq!(words.at, Some(0));
        words.close();
        assert_eq!(words.key(OfferKey::Down, "없는 것"), None);
        assert_eq!((words.offers.len(), words.at), (0, None));
        assert_eq!(words.key(OfferKey::Up, ""), None);
        assert_eq!(words.at, None);
    }
}
