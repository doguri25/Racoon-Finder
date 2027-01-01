//! What is asked of the names ([`Ask`]).

use std::ffi::OsStr;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use crate::store::ItemKind;

/// A test of a name as it is written, for what the parts of an [`Ask`] cannot say.
pub type NameTest = Arc<dyn Fn(&OsStr) -> bool + Send + Sync>;

/// One thing a name or a path is asked for. The texts are folded ([`crate::folded`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// The name holds the text.
    Has(String),
    /// The whole name is these texts one after the other, with anything or nothing between each two: what
    /// is between the `*` of a pattern, so that `*.hwp` is `["", ".hwp"]`. A `?` in them stands for any one
    /// letter.
    Like(Vec<String>),
    /// The name of the item or of a folder above it holds the text. One with a `/` goes over the names of
    /// folders that are in one another: `docs/re` is found in `my docs/report.txt`. What is between two `/`
    /// may have `*` and `?`, and is then the whole of a name. A question has 61 of these at most, as each
    /// takes memory for every item: one more is looked for as [`Part::Has`], and so finds nothing if it has
    /// a `/`.
    InPath(String),
}

/// Parts of which one has to match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnyOf {
    pub parts: Vec<Part>,
    /// Whether none of them may match instead.
    pub not: bool,
}

/// What an item has to be like to be found: all of it has to hold. The default one is met by every item
/// that is not hidden.
#[derive(Clone, Default)]
pub struct Ask {
    pub all: Vec<AnyOf>,
    /// The kinds that are left out.
    pub not_kinds: Vec<ItemKind>,
    /// Groups of extensions, without their dot. A file has to have one of each group: one of the kind that
    /// was chosen, say, and one of those that were typed. A group with none in it matches nothing. Only a
    /// file has an extension.
    pub extensions: Vec<Vec<String>>,
    /// The least and the most bytes. With either of them only a file is found.
    pub size: (Option<u64>, Option<u64>),
    /// From when on and before when it was changed. With either of them an item that does not say is not
    /// found.
    pub modified: (Option<SystemTime>, Option<SystemTime>),
    /// The same of when it was made.
    pub created: (Option<SystemTime>, Option<SystemTime>),
    /// Whether hidden items are found too, and those below a hidden folder.
    pub hidden: bool,
    pub also: Option<NameTest>,
}

impl Ask {
    /// Whether nothing is asked for, so that every item would be found.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
            && self.not_kinds.is_empty()
            && self.extensions.is_empty()
            && self.size == (None, None)
            && self.modified == (None, None)
            && self.created == (None, None)
            && self.also.is_none()
    }
}

impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ask")
            .field("all", &self.all)
            .field("not_kinds", &self.not_kinds)
            .field("extensions", &self.extensions)
            .field("size", &self.size)
            .field("modified", &self.modified)
            .field("created", &self.created)
            .field("hidden", &self.hidden)
            .field("also", &self.also.is_some())
            .finish()
    }
}
