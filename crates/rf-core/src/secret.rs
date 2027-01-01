//! A text that nobody may see: the key of an AI service, the password of a server.

use std::fmt;

use zeroize::Zeroizing;

/// A text that nobody may see. Its memory is wiped when it goes, and so is that of each of its clones.
///
/// It is in no log, error or settings file by accident: `{:?}` of it, and of what has it in it, prints
/// `Secret`, and it has no `Display`, `Serialize` or `PartialEq` (a comparison that ends at the first
/// difference tells how much of a guess was right). [`expose`](Self::expose) is the one way out, which a
/// reader of the code can look for.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Takes the text over. What was copied before, or left behind by a `String` that grew to hold it, is
    /// not wiped: the text is best made in one piece and given at once.
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The text, for the one who hands it on. A copy of it is not wiped.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fmt::Display;

    use zeroize::ZeroizeOnDrop;

    use super::*;

    const KEY: &str = "sk-test-0123456789";

    fn secret() -> Secret {
        Secret::new(KEY.to_owned())
    }

    /// Something of the app's that has a secret in it, and is written to a log with `{:?}`.
    #[derive(Debug)]
    #[allow(dead_code, reason = "read by `Debug` alone")]
    struct Holder {
        name: &'static str,
        secret: Secret,
        more: HashMap<String, Option<Secret>>,
    }

    #[test]
    fn a_secret_shows_nothing() {
        let holder = Holder {
            name: "ai.test",
            secret: secret(),
            more: HashMap::from([("ai.other".to_owned(), Some(secret()))]),
        };
        assert_eq!(format!("{:?}", secret()), "Secret");
        assert_eq!(format!("{:#?}", secret()), "Secret");
        for shown in [format!("{holder:?}"), format!("{holder:#?}")] {
            assert!(shown.contains("ai.test"), "{shown}");
            assert!(!shown.contains("0123"), "{shown}");
            assert!(!shown.contains("sk-"), "{shown}");
        }
    }

    /// Nor how long it is, which narrows down whose it is.
    #[test]
    fn every_secret_looks_the_same() {
        let (empty, long) = (Secret::new(String::new()), Secret::new("k".repeat(512)));
        assert_eq!(format!("{empty:?}"), format!("{long:?}"));
    }

    #[test]
    fn a_secret_is_exposed_as_it_was_given() {
        assert_eq!(secret().expose(), KEY);
        assert_eq!(secret().clone().expose(), KEY);
        assert_eq!(Secret::new(String::new()).expose(), "");
    }

    /// Does not build when `Secret` has a trait that shows it, writes it or compares it in a time that
    /// tells how much of it is right: `here` is then one of two.
    #[test]
    fn a_secret_has_no_way_out_but_one() {
        macro_rules! has_none_of {
            ($($bound:path),+) => {$({
                trait Without<Which> {
                    fn here() {}
                }
                struct Found;
                impl<T: ?Sized> Without<()> for T {}
                impl<T: ?Sized + $bound> Without<Found> for T {}
                <Secret as Without<_>>::here();
            })+};
        }
        has_none_of!(Display, serde::Serialize, PartialEq);
    }

    /// The type of what it holds wipes its memory. That it does cannot be looked at: the memory is not
    /// the test's any more then.
    #[test]
    fn a_secret_is_wiped_when_it_goes() {
        fn is_wiped(_: &impl ZeroizeOnDrop) {}
        is_wiped(&secret().0);
    }
}
