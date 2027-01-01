//! Stands in for the crate of this name on crates.io, which is more than two megabytes of the syntaxes of
//! programming languages and of themes for them, for `typst-library`: the only one that asks for it.
//!
//! Typst colors code with them. The documents that rf-convert has Typst set are written by `office2pdf`, which
//! sets no code; if it did, the code would be there without colors, as that of a language Typst does not know.

/// The syntaxes.
pub mod syntax {
    use syntect::parsing::SyntaxSet;

    /// None.
    pub fn extra_no_newlines() -> SyntaxSet {
        SyntaxSet::new()
    }
}

#[cfg(test)]
mod tests {
    use super::syntax::extra_no_newlines;

    #[test]
    fn it_knows_no_language() {
        assert!(extra_no_newlines().find_syntax_by_token("rust").is_none());
    }
}
