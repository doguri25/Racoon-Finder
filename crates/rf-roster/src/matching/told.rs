//! What the name of a file says, put together from the names and the numbers in it, and with its folder.

use super::look::Look;
use super::names::Found;
use super::{Matcher, Why};

/// A [`Fit`](super::Fit) with the places of the pupils in the list.
pub(super) enum Say {
    Sure(Vec<usize>, Why),
    Ask(Vec<usize>, Why),
    Nobody,
}

pub(super) struct Told {
    pub(super) say: Say,
    /// The pupils that the name itself means, when it has to be asked.
    pub(super) named: Vec<usize>,
    /// Whose the names are that are words as well (`정다운`) and stand by themselves, name by name.
    pub(super) standing: Vec<Vec<usize>>,
    /// Whether a number says that it is the file of another class.
    pub(super) is_elsewhere: bool,
}

impl Told {
    pub(super) fn new(say: Say) -> Told {
        Told {
            say,
            named: Vec::new(),
            standing: Vec::new(),
            is_elsewhere: false,
        }
    }

    /// What the file says in a folder that says `folder`.
    pub(super) fn within(self, folder: Told) -> Say {
        match folder.say {
            Say::Sure(who, _) => match who.as_slice() {
                [owner] => self.within_one(*owner),
                _ => self.within_group(who),
            },
            // A folder that two could have tells as much as the name of a file.
            Say::Ask(who, why @ (Why::SameName | Why::OtherNumber(_) | Why::TwoNames))
                if matches!(self.say, Say::Nobody) && !self.is_elsewhere =>
            {
                Say::Ask(who, why)
            }
            _ => self.say,
        }
    }

    /// What it says in the folder of `owner`.
    fn within_one(self, owner: usize) -> Say {
        let with = |who: Vec<usize>| with(who, &[owner]);
        let is_named = self.named.contains(&owner);
        let mut standing = self.standing.iter();
        let stands = self.standing.iter().any(|who| who.contains(&owner));
        match self.say {
            Say::Nobody if self.is_elsewhere => Say::Ask(vec![owner], Why::FolderDiffers),
            Say::Sure(who, why) if who.contains(&owner) => Say::Sure(who, why),
            Say::Ask(who, Why::TwoNames) => Say::Ask(with(who), Why::TwoNames),
            // `정다운.hwp`: a word, but what else should it be here?
            Say::Ask(who, Why::InAWord) if standing.any(|one| !one.contains(&owner)) => {
                let why = if stands {
                    Why::TwoNames
                } else {
                    Why::FolderDiffers
                };
                Say::Ask(with(who), why)
            }
            Say::Ask(..) if is_named => Say::Sure(vec![owner], Why::Folder),
            // Two of one name in a group: the folder says nothing about the others of it.
            Say::Ask(who, Why::SameName) if who.contains(&owner) => Say::Ask(who, Why::SameName),
            Say::Sure(who, _)
            | Say::Ask(
                who,
                Why::SameName | Why::OtherNumber(_) | Why::OtherClass | Why::OneLetter,
            ) => Say::Ask(with(who), Why::FolderDiffers),
            // A number, a given name or a part of a word says less than the folder does.
            Say::Ask(..) | Say::Nobody => Say::Sure(vec![owner], Why::Folder),
        }
    }

    /// What it says in the folder of a group. One of them may have a file of their own there, so that what
    /// points to somebody is asked about; but none of the group is forgotten over it.
    fn within_group(self, group: Vec<usize>) -> Say {
        match self.say {
            Say::Nobody if self.is_elsewhere => Say::Ask(group, Why::FolderDiffers),
            Say::Nobody => Say::Sure(group, Why::Folder),
            Say::Sure(who, why) if who.iter().any(|one| group.contains(one)) => Say::Sure(who, why),
            Say::Sure(who, _) => Say::Ask(with(who, &group), Why::FolderDiffers),
            Say::Ask(who, why) => Say::Ask(with(who, &group), why),
        }
    }
}

/// `who` and those of `others` who are not among them.
fn with(mut who: Vec<usize>, others: &[usize]) -> Vec<usize> {
    for other in others {
        if !who.contains(other) {
            who.push(*other);
        }
    }
    who
}

impl Matcher {
    /// What the name of a file or a folder says.
    pub(super) fn told(&self, look: &Look<'_>) -> Told {
        let doubts = look.found.iter().map(|found| (*found, look.doubt(found)));
        let doubts: Vec<(Found, Option<Why>)> = doubts.collect();
        let clear = doubts.iter().filter(|(_, why)| why.is_none());
        let clear: Vec<Found> = clear.map(|(found, _)| *found).collect();
        let same = |one: &Found, other: &Found| {
            let owners = &look.name(other).owners;
            look.name(one)
                .owners
                .iter()
                .any(|owner| owners.contains(owner))
        };
        let doubtful = doubts
            .iter()
            .filter_map(|(found, why)| why.map(|why| (*found, why)));
        let doubtful = doubtful.filter(|(found, _)| !clear.iter().any(|other| same(found, other)));
        // Who has left is known by a clear name alone.
        let is_here = |found: &Found| {
            let mut owners = look.name(found).owners.iter();
            owners.any(|owner| !self.pupils[*owner].left)
        };
        let doubtful: Vec<(Found, Why)> = doubtful.filter(|(found, _)| is_here(found)).collect();
        let Some(first) = clear.first() else {
            return look.doubtful(&doubtful);
        };
        let mut others = doubtful;
        others.retain(|(found, _)| look.counts(found));
        let in_order = |names: &mut Vec<Found>| names.sort_by_key(|found| found.from);
        let mut names = clear.clone();
        names.extend(others.iter().map(|(found, _)| *found));
        in_order(&mut names);
        let fellows = look.fellows(&names);
        if others.is_empty() && fellows.is_empty() {
            // One who is named twice is one. Where the number stands beside the name it says the most.
            if clear.iter().all(|found| same(found, first)) {
                let best = clear.iter().find(|found| look.own(found).is_some());
                return look.single(best.unwrap_or(first));
            }
            if look.is_group(&clear) {
                return look.group(&clear);
            }
        }
        // The one with a number has written about the others, but not when they are in a row.
        let owners: Vec<&Found> = clear.iter().filter(|found| look.is_owner(found)).collect();
        if let [owner, more @ ..] = owners.as_slice()
            && more.iter().all(|found| same(found, owner))
        {
            let others = others.iter().filter(|(_, why)| *why != Why::About);
            let mut meant = clear.clone();
            meant.extend(others.map(|(found, _)| *found));
            let owner_alone = std::slice::from_ref(*owner);
            if !look.has_fellow(owner, &meant) && look.fellows(owner_alone).is_empty() {
                return look.single(owner);
            }
        }
        Told::new(Say::Ask(with(look.all_of(&names), &fellows), Why::TwoNames))
    }
}

impl Look<'_> {
    /// What one name that is clear says.
    fn single(&self, found: &Found) -> Told {
        let settled = self.settled(found);
        let Some(stated) = settled.against else {
            let is_one = settled.owners.len() == 1;
            let named = settled.owners.clone();
            let say = if is_one {
                Say::Sure(settled.owners, Why::Name)
            } else {
                Say::Ask(settled.owners, Why::SameName)
            };
            return Told {
                named,
                ..Told::new(say)
            };
        };
        let named = settled.owners;
        let mut who = named.clone();
        let others = self.all.with_number(stated);
        who.extend(others.filter(|owner| !named.contains(owner)));
        let is_of_class = named
            .iter()
            .any(|owner| self.all.is_of_class(stated, *owner));
        let why = match stated.number {
            Some(number) if is_of_class => Why::OtherNumber(number),
            _ => Why::OtherClass,
        };
        Told {
            named,
            ..Told::new(Say::Ask(who, why))
        }
    }

    /// What names say that may be none.
    fn doubtful(&self, doubtful: &[(Found, Why)]) -> Told {
        if let [(found, _)] = doubtful
            && self.settled(found).against.is_some()
        {
            return self.single(found);
        }
        let standing = doubtful.iter().filter(|(found, why)| {
            let is_whole = self.stands(found) && !found.is_spread && !self.is_cut(found);
            *why == Why::InAWord && is_whole && self.name(found).is_word()
        });
        let standing = standing.map(|(found, _)| self.name(found).owners.clone());
        Told {
            standing: standing.collect(),
            ..self.guess(doubtful)
        }
    }

    /// What the names of a group say.
    fn group(&self, names: &[Found]) -> Told {
        let settled: Vec<_> = names.iter().map(|found| self.settled(found)).collect();
        let who = self.all_of(names);
        Told::new(if settled.iter().any(|one| one.against.is_some()) {
            Say::Ask(who, Why::TwoNames)
        } else if settled.iter().any(|one| one.owners.len() > 1) {
            Say::Ask(who, Why::SameName)
        } else {
            Say::Sure(who, Why::Name)
        })
    }

    /// The pupils of all these names, each once, with those whose name may have been cut, and last those
    /// with a number that is against a name.
    fn all_of(&self, names: &[Found]) -> Vec<usize> {
        let mut who = Vec::new();
        let mut by_number = Vec::new();
        for found in names {
            let settled = self.settled(found);
            let longer = self.longer(found).filter(|_| self.is_cut(found));
            who = with(who, &settled.owners);
            who = with(who, &longer.collect::<Vec<usize>>());
            by_number.extend(
                settled
                    .against
                    .into_iter()
                    .flat_map(|stated| self.all.with_number(stated)),
            );
        }
        with(who, &by_number)
    }
}
