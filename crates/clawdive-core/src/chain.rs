//! The logic of a hash chain, apart from the hash.
//!
//! The approval log and the record of what tasks did are files of the
//! user's own, each a list of entries in which every entry carries a
//! number and a hash of itself and of the entry before it. Checking such a
//! file has two parts. One is the hash, SHA-256, and the reading of lines;
//! that is the engine's. The other is what is done with the hashes: what
//! each entry has to follow on, which numbers are expected, what counts as
//! a break, and how the file's end is held against a copy of it kept
//! somewhere else. That part is here, written for any kind of hash, so
//! that it can be checked with one for which no two inputs ever give the
//! same result. See the proofs for what follows from it.

/// What an entry has to follow on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Follows<'a, Hash> {
    /// Nothing: it is the first line of the file.
    Genesis,
    /// Lines from before the file was chained. The first entry of the
    /// chain follows on all of them together.
    Earlier,
    /// The entry before it, by its hash.
    Entry(&'a Hash),
}

/// What is wrong at a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// A line without a hash where the chain has begun.
    Unchained,
    /// The first entry of the chain does not follow on the lines before it.
    FirstDoesNotFollow,
    /// An entry does not follow on the entry before it.
    DoesNotFollow,
    /// An entry does not carry the number that belongs there.
    Number {
        /// The number it carries, if it carries one.
        found: Option<u64>,
        /// The number that belongs there.
        expected: u64,
    },
}

/// A walk along a chain, entry by entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk<Hash> {
    /// Entries in the chain so far.
    pub entries: u64,
    /// Lines from before there was a chain.
    pub earlier_lines: u64,
    /// How many things were wrong so far.
    pub faults: u64,
    /// The number of the last entry.
    seq: u64,
    /// The hash of the last entry.
    previous: Option<Hash>,
}

impl<Hash: Clone + PartialEq> Default for Walk<Hash> {
    fn default() -> Self {
        Walk { entries: 0, earlier_lines: 0, faults: 0, seq: 0, previous: None }
    }
}

impl<Hash: Clone + PartialEq> Walk<Hash> {
    /// Whether the chain holds from its first entry to where the walk is.
    pub fn intact(&self) -> bool {
        self.faults == 0
    }

    /// The last entry: its number and its hash. `None` before the first.
    pub fn head(&self) -> Option<(u64, &Hash)> {
        self.previous.as_ref().map(|hash| (self.seq, hash))
    }

    /// The number of the last entry, and 0 before the first.
    pub fn last(&self) -> u64 {
        self.head().map_or(0, |(seq, _)| seq)
    }

    /// Takes in a line that carries no hash. Before the chain begins it is
    /// a line from earlier times; after that it has no business there.
    pub fn unchained(&mut self) -> Option<Fault> {
        if self.previous.is_none() {
            self.earlier_lines = self.earlier_lines.saturating_add(1);
            None
        } else {
            self.faults = self.faults.saturating_add(1);
            Some(Fault::Unchained)
        }
    }

    /// Takes in an entry: the hash it carries, the number it carries, and
    /// `link`, which says what hash this entry has if it follows on what
    /// it is handed. Returns what is wrong with it: with its link, and
    /// with its number.
    pub fn entry(
        &mut self,
        hash: &Hash,
        seq: Option<u64>,
        link: impl FnOnce(Follows<'_, Hash>) -> Hash,
    ) -> [Option<Fault>; 2] {
        let follows = match &self.previous {
            Some(previous) => Follows::Entry(previous),
            None if self.earlier_lines == 0 => Follows::Genesis,
            None => Follows::Earlier,
        };
        let first_after_earlier = matches!(follows, Follows::Earlier);
        let mut found = [None, None];
        if link(follows) != *hash {
            found[0] =
                Some(if first_after_earlier { Fault::FirstDoesNotFollow } else { Fault::DoesNotFollow });
        }
        // After the largest number there is none: whatever follows it is
        // out of place.
        let expected = self.seq.checked_add(1);
        if seq.is_none() || seq != expected {
            found[1] = Some(Fault::Number { found: seq, expected: expected.unwrap_or(u64::MAX) });
        }
        self.faults = self.faults.saturating_add(found.iter().flatten().count() as u64);
        self.seq = seq.or(expected).unwrap_or(u64::MAX);
        self.entries = self.entries.saturating_add(1);
        self.previous = Some(hash.clone());
        found
    }
}

/// The number an entry gets that is written after the entry numbered
/// `last`, or first in a file. After the largest number there is no next
/// one, and the same number is given again; a check of the chain reports
/// that.
pub fn number_after(last: Option<u64>) -> u64 {
    last.map_or(1, |last| last.saturating_add(1))
}

/// How a file's last entry stands against a copy of an earlier end of it,
/// kept somewhere else: its anchor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Against {
    /// The file ends exactly where the anchor says.
    Matches,
    /// The file has gone on since the anchor was written. `true` if the
    /// entry the anchor names is in the file with the anchor's hash.
    Later(bool),
    /// The file ends before the anchor: entries are missing from its end.
    Missing(u64),
    /// Same length, another hash: the file was rewritten.
    Rewritten,
}

/// Whether the entry that an anchor names is in the file with the
/// anchor's hash. `entries` are the file's entries in order, each with
/// its number and whether its hash is the anchor's. The first entry with
/// the anchor's number is the one that counts.
pub fn names(mut entries: impl Iterator<Item = (Option<u64>, bool)>, anchor: u64) -> bool {
    entries.find(|(seq, _)| *seq == Some(anchor)).is_some_and(|(_, same)| same)
}

/// Compares a file with an anchor. `last` is the number of the file's last
/// entry, 0 for none; `anchor` the number the anchor names; `same` whether
/// that entry is in the file with the anchor's hash ([`names`]).
pub fn against(last: u64, anchor: u64, same: bool) -> Against {
    if last < anchor {
        return Against::Missing(anchor - last);
    }
    match (last == anchor, same) {
        (true, true) => Against::Matches,
        (true, false) => Against::Rewritten,
        (false, same) => Against::Later(same),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in hash for tests: the sum of what it follows on and the
    /// entry. Not free of collisions, and not meant to be.
    fn link(follows: Follows<'_, u32>, body: u32) -> u32 {
        let before = match follows {
            Follows::Genesis => 0,
            Follows::Earlier => 7,
            Follows::Entry(hash) => *hash,
        };
        before.wrapping_mul(31).wrapping_add(body)
    }

    #[test]
    fn a_chain_written_in_order_is_intact_and_ends_at_its_count() {
        let mut walk = Walk::<u32>::default();
        let mut previous = Follows::Genesis;
        let mut hashes = Vec::new();
        for (index, body) in [5u32, 9, 2].into_iter().enumerate() {
            hashes.push(link(previous, body));
            let hash = hashes[index];
            let found = walk.entry(&hash, Some(index as u64 + 1), |follows| link(follows, body));
            assert_eq!(found, [None, None]);
            previous = Follows::Entry(&hashes[index]);
        }
        assert!(walk.intact());
        assert_eq!((walk.entries, walk.last()), (3, 3));
        assert_eq!(walk.head(), Some((3, &hashes[2])));
        // A line without a hash has no place after the chain has begun.
        assert_eq!(walk.unchained(), Some(Fault::Unchained));
        assert!(!walk.intact());
    }

    #[test]
    fn what_does_not_follow_or_is_misnumbered_is_a_fault() {
        let mut walk = Walk::<u32>::default();
        assert_eq!(walk.unchained(), None);
        assert_eq!(walk.earlier_lines, 1);
        // The first entry follows on the lines before it, and this one
        // carries the hash of an entry that follows on nothing.
        let wrong = link(Follows::Genesis, 5);
        let found = walk.entry(&wrong, Some(1), |follows| link(follows, 5));
        assert_eq!(found, [Some(Fault::FirstDoesNotFollow), None]);
        let second = link(Follows::Entry(&wrong), 6);
        let found = walk.entry(&second, Some(5), |follows| link(follows, 6));
        assert_eq!(found, [None, Some(Fault::Number { found: Some(5), expected: 2 })]);
        // The walk goes on from the number it found.
        let third = link(Follows::Entry(&second), 7);
        assert_eq!(
            walk.entry(&third, None, |follows| link(follows, 7))[1],
            Some(Fault::Number { found: None, expected: 6 })
        );
        assert_eq!(walk.faults, 3);
    }

    #[test]
    fn the_largest_number_has_no_successor() {
        let mut walk = Walk::<u32>::default();
        let first = link(Follows::Genesis, 1);
        walk.entry(&first, Some(u64::MAX), |follows| link(follows, 1));
        let second = link(Follows::Entry(&first), 2);
        let found = walk.entry(&second, Some(1), |follows| link(follows, 2));
        assert_eq!(found[1], Some(Fault::Number { found: Some(1), expected: u64::MAX }));
        assert_eq!(
            (number_after(None), number_after(Some(41)), number_after(Some(u64::MAX))),
            (1, 42, u64::MAX)
        );
    }

    #[test]
    fn a_file_is_held_against_its_anchor() {
        assert_eq!(against(5, 5, true), Against::Matches);
        assert_eq!(against(5, 5, false), Against::Rewritten);
        assert_eq!(against(3, 5, true), Against::Missing(2));
        assert_eq!(against(0, 5, false), Against::Missing(5));
        assert_eq!(against(7, 5, true), Against::Later(true));
        assert_eq!(against(7, 5, false), Against::Later(false));
        // The first entry with the anchor's number is the one that counts.
        let entries = [(Some(1), false), (Some(2), true), (Some(2), false), (None, true)];
        assert!(names(entries.into_iter(), 2));
        assert!(!names(entries.into_iter(), 1));
        assert!(!names(entries.into_iter(), 9));
    }
}
