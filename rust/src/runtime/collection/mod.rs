//! IndexMap 提供插入顺序；这里只补 Dever 的顺序相等和字面量重复键合同。

use indexmap::{IndexMap, map::Entry};
use std::{borrow::Borrow, hash::Hash};

#[derive(Clone, Debug)]
pub struct Map<Key, Value> {
    values: IndexMap<Key, Value, ahash::RandomState>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapEntry<Key, Value> {
    pub f0: Key,
    pub f1: Value,
}

impl<Key: Eq + Hash, Value> Map<Key, Value> {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            values: IndexMap::with_capacity_and_hasher(capacity, ahash::RandomState::new()),
        }
    }

    pub fn into_entries(self) -> Vec<MapEntry<Key, Value>> {
        self.values
            .into_iter()
            .map(|(f0, f1)| MapEntry { f0, f1 })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Key, &Value)> {
        self.values.iter()
    }

    pub fn insert_unique(&mut self, key: Key, value: Value) -> bool {
        if let Entry::Vacant(entry) = self.values.entry(key) {
            entry.insert(value);
            true
        } else {
            false
        }
    }

    pub fn put(&mut self, key: Key, value: Value) {
        self.values.insert(key, value);
    }

    pub fn get<Query: Eq + Hash + ?Sized>(&self, key: &Query) -> Option<&Value>
    where
        Key: Borrow<Query>,
    {
        self.values.get(key)
    }

    pub fn remove<Query: Eq + Hash + ?Sized>(&mut self, key: &Query)
    where
        Key: Borrow<Query>,
    {
        // 保留其他键的插入顺序；swap_remove 会把末项移到删除位置。
        self.values.shift_remove(key);
    }
}

impl<Key: Eq + Hash, Value> Map<Key, Vec<Value>> {
    pub fn push_group(&mut self, key: Key, value: Value) {
        self.values.entry(key).or_default().push(value);
    }
}

impl<Key: PartialEq, Value: PartialEq> PartialEq for Map<Key, Value> {
    fn eq(&self, other: &Self) -> bool {
        self.values.len() == other.values.len() && self.values.iter().eq(other.values.iter())
    }
}

impl<Key: Eq, Value: Eq> Eq for Map<Key, Value> {}
