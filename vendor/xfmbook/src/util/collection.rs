// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
pub(crate) trait Keyed {
    type Key: ?Sized + Eq;

    fn key(&self) -> &Self::Key;
}

/// Hashmap alternative for very small collections that are typically less than 5 entries.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeyedVec<K>(pub(crate) Vec<K>);

impl<K: Keyed> KeyedVec<K> {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&K> {
        self.0.get(index)
    }

    pub fn by_key(&self, key: &K::Key) -> Option<&K> {
        self.0.iter().find(|entry| entry.key() == key)
    }

    pub fn has_key(&self, key: &K::Key) -> bool {
        self.0.iter().any(|entry| entry.key() == key)
    }
}

impl<K: Keyed + PartialEq> PartialEq<Self> for KeyedVec<K> {
    fn eq(&self, other: &Self) -> bool {
        if self.0.len() != other.0.len() {
            return false;
        }
        // If every key in 'self' exists in 'other' with the same value, they are equal.
        self.0.iter().all(|entry| {
            // This is quick as there are typically less than 5 elements
            other
                .by_key(entry.key())
                .is_some_and(|other_entry| entry == other_entry)
        })
    }
}
