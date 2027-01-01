//! Words that a 한글 document has, and that are not in its text: somebody took them out while changes were
//! tracked, whether the document shows them or not; or somebody added them, and the document does not show
//! that.
//!
//! `rhwp` leaves out what is not shown and tells nobody, shows the rest as if it was text, and reads no file
//! whose changes are more than it expects, or end in another paragraph than they begin in. So these words
//! are taken out of the file before it is read.

pub(super) mod hwp;
pub(super) mod hwpx;

/// Why some words are not in the text of a document.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gone {
    Deleted,
    Unseen,
}

/// The words of a document that are not in its text.
#[derive(Default)]
pub(super) struct Gathered {
    /// What was taken out. What stood next to each other is a line, and so is each paragraph.
    pub deleted: String,
    /// What was added, and is not shown.
    pub unseen: String,
    /// The document without all these, unless it is read without them anyway.
    pub without: Option<Vec<u8>>,
}

impl Gathered {
    fn of(&mut self, gone: Gone) -> &mut String {
        match gone {
            Gone::Deleted => &mut self.deleted,
            Gone::Unseen => &mut self.unseen,
        }
    }

    /// Ends what stood next to each other.
    fn end_line(&mut self) {
        for text in [&mut self.deleted, &mut self.unseen] {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
        }
    }
}
