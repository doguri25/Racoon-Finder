//! A store without what is gone: made anew, or written to the disk, a block at a time.

use std::path::PathBuf;

use super::{BLOCK, Block, FOLDER, IS_TOP, NONE, Store, TOP};
use crate::above::Above;

/// The blocks of a store without what is gone, one after the other ([`Store::packing`]). Which item comes
/// next in a folder they do not say ([`Store::of_blocks`]).
pub(crate) struct Packing<'a> {
    store: &'a Store,
    /// The number that each item has in them, [`NONE`] for one that is gone.
    numbers: Vec<u32>,
    next: u32,
    left: u32,
}

impl Packing<'_> {
    /// How many items they have, the top folder among them.
    pub(crate) fn len(&self) -> u32 {
        self.left
    }
}

impl Iterator for Packing<'_> {
    type Item = Block;

    fn next(&mut self) -> Option<Block> {
        if self.left == 0 {
            return None;
        }
        let mut block = Block::default();
        while self.left > 0 && block.len() < BLOCK {
            let id = self.next;
            self.next += 1;
            if self.numbers[id as usize] == NONE {
                continue;
            }
            let parent = self.numbers[self.store.parent(id) as usize];
            let (from, at) = self.store.place(id);
            let mut facts = from.facts(at);
            facts.flags |= from.flags[at] & IS_TOP;
            block.push(from.kept(at), facts, parent, NONE);
            self.left -= 1;
        }
        Some(block)
    }
}

impl Store {
    /// [`Store::packed`], and the new number of each item, by its old one: [`NONE`] for one that is gone.
    pub(crate) fn packed_anew(&self) -> (Store, Vec<u32>) {
        let mut packing = self.packing();
        let mut blocks: Vec<Block> = packing.by_ref().collect();
        if let Some(last) = blocks.last_mut() {
            last.shrink();
        }
        (Store::of_blocks(self.root.clone(), blocks), packing.numbers)
    }

    pub(crate) fn packing(&self) -> Packing<'_> {
        let mut numbers = vec![NONE; self.written as usize];
        let mut left = 0;
        let above = Above::new(self, &[]);
        for id in self.ids() {
            if self.removed == 0 || self.is_there(&above, id) {
                numbers[id as usize] = left;
                left += 1;
            }
        }
        Packing {
            store: self,
            numbers,
            next: 0,
            left,
        }
    }

    /// The store of those blocks, of which each but the last is full and the first begins with the top
    /// folder: which items a folder has is told by what the items say of their folder.
    pub(crate) fn of_blocks(root: PathBuf, blocks: Vec<Block>) -> Store {
        let written = blocks.iter().map(Block::len).sum::<usize>();
        let mut store = Store {
            root,
            blocks,
            written: u32::try_from(written).unwrap_or(NONE),
            removed: 0,
        };
        // The last one first: each goes before those that are there, so the first one comes first.
        for id in (TOP + 1..store.written).rev() {
            let folder = store.parent(id);
            let (block, at) = store.place_mut(folder);
            let next = std::mem::replace(&mut block.size[at], id);
            let (block, at) = store.place_mut(id);
            block.next[at] = next;
        }
        store
    }

    /// Whether the first item of `blocks` and no other is the top folder, every item is in a folder of them,
    /// and the way up from each comes to the top. What is read from a disk may say anything.
    pub(crate) fn is_a_tree(blocks: &[Block]) -> bool {
        let mut flags = blocks.iter().flat_map(|block| &block.flags);
        if flags.next() != Some(&(FOLDER | IS_TOP)) || flags.any(|flags| flags & IS_TOP != 0) {
            return false;
        }
        let count: usize = blocks.iter().map(Block::len).sum();
        let of = |id: u32| {
            let at = id as usize;
            blocks.get(at / BLOCK).map(|block| (block, at % BLOCK))
        };
        let parent = |id: u32| {
            let (block, at) = of(id)?;
            let parent = *block.parent.get(at)?;
            let (folder, at) = of(parent)?;
            (folder.flags.get(at)? & FOLDER != 0).then_some(parent)
        };
        // What the way up was looked at from: none yet, this time, or one that came to the top.
        let mut seen = vec![0_u8; count];
        if let Some(top) = seen.first_mut() {
            *top = 2;
        }
        let mut way = Vec::new();
        for id in 1..count {
            let Ok(mut at) = u32::try_from(id) else {
                return false;
            };
            while seen[at as usize] == 0 {
                seen[at as usize] = 1;
                way.push(at);
                match parent(at) {
                    Some(parent) => at = parent,
                    None => return false,
                }
            }
            if seen[at as usize] == 1 {
                return false;
            }
            for at in way.drain(..) {
                seen[at as usize] = 2;
            }
        }
        true
    }
}
