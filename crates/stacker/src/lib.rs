//! Stands in for the crate of this name on crates.io, which compiles C and assembler, for `typst-eval`:
//! the only one that asks for it.
//!
//! That one has a program go on on a new stack once the one it is on is nearly used up. Typst calls it for
//! each call of a function, which go 80 deep at most. A thread with a large stack does the same, and
//! rf-convert runs it on one.

/// Runs `callback`, on the stack that is there.
pub fn maybe_grow<R, F: FnOnce() -> R>(_red_zone: usize, _stack_size: usize, callback: F) -> R {
    callback()
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_gives_what_the_work_gives() {
        assert_eq!(super::maybe_grow(1, 2, || 3), 3);
    }
}
