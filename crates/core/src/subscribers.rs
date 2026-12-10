//! Keep up to three subscriber edges inline in the same enum footprint as a
//! BTreeSet while preserving Key order for fan-out and invalidation schedules.
use std::collections::{BTreeSet, btree_set};

use super::Key;

#[derive(Default)]
pub(super) enum Subscribers {
    #[default]
    Empty,
    One(Key),
    Two([Key; 2]),
    Three([Key; 3]),
    Many(BTreeSet<Key>),
}
impl Subscribers {
    pub(super) fn new() -> Self {
        Self::Empty
    }
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::One(_) => 1,
            Self::Two(_) => 2,
            Self::Three(_) => 3,
            Self::Many(keys) => keys.len(),
        }
    }
    pub(super) fn insert(&mut self, key: Key) {
        match self {
            Self::Empty => *self = Self::One(key),
            Self::One(previous) if *previous == key => {}
            Self::One(previous) => {
                let pair = if *previous < key {
                    [*previous, key]
                } else {
                    [key, *previous]
                };
                *self = Self::Two(pair);
            }
            Self::Two(pair) => {
                if pair.contains(&key) {
                    return;
                }
                let mut triple = [pair[0], pair[1], key];
                triple.sort_unstable();
                *self = Self::Three(triple);
            }
            Self::Three(triple) => {
                if triple.contains(&key) {
                    return;
                }
                *self = Self::Many(BTreeSet::from([triple[0], triple[1], triple[2], key]));
            }
            Self::Many(keys) => {
                keys.insert(key);
            }
        }
    }
    pub(super) fn remove(&mut self, key: &Key) {
        match self {
            Self::One(previous) if previous == key => *self = Self::Empty,
            Self::Two([a, b]) if a == key => *self = Self::One(*b),
            Self::Two([a, b]) if b == key => *self = Self::One(*a),
            Self::Three([a, b, c]) if a == key => *self = Self::Two([*b, *c]),
            Self::Three([a, b, c]) if b == key => *self = Self::Two([*a, *c]),
            Self::Three([a, b, c]) if c == key => *self = Self::Two([*a, *b]),
            Self::Many(keys) => {
                keys.remove(key);
                if keys.len() == 3 {
                    let mut iter = keys.iter().copied();
                    *self = Self::Three([
                        iter.next().expect("first"),
                        iter.next().expect("second"),
                        iter.next().expect("third"),
                    ]);
                }
            }
            _ => {}
        }
    }
    pub(super) fn iter(&self) -> Iter<'_> {
        match self {
            Self::Empty => Iter::Inline([].iter()),
            Self::One(key) => Iter::Inline(std::slice::from_ref(key).iter()),
            Self::Two(pair) => Iter::Inline(pair.iter()),
            Self::Three(triple) => Iter::Inline(triple.iter()),
            Self::Many(keys) => Iter::Many(keys.iter()),
        }
    }
}
pub(super) enum Iter<'a> {
    Inline(std::slice::Iter<'a, Key>),
    Many(btree_set::Iter<'a, Key>),
}
impl<'a> Iterator for Iter<'a> {
    type Item = &'a Key;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Inline(keys) => keys.next(),
            Self::Many(keys) => keys.next(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transitions_preserve_order_and_membership() {
        let mut actual = Subscribers::new();
        let mut expected = BTreeSet::new();
        let mut random = 1u64;
        for _ in 0..4096 {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            let key = Key::unpack((random >> 32) % 31);
            if random & 8 == 0 {
                actual.insert(key);
                expected.insert(key);
            } else {
                actual.remove(&key);
                expected.remove(&key);
            }
            assert_eq!(actual.len(), expected.len());
            assert!(actual.iter().eq(expected.iter()));
        }
        for key in expected {
            actual.remove(&key);
        }
        assert_eq!(actual.len(), 0);
        assert!(matches!(actual, Subscribers::Empty));
    }
}
