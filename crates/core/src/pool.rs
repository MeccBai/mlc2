use crate::{FileId, arena::Index};
use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
};
pub trait Key: Clone + Eq + std::hash::Hash {}
impl<K: Clone + Eq + std::hash::Hash> Key for K {}
pub trait Value: Clone + Eq + std::fmt::Debug {}
impl<T: Clone + Eq + std::fmt::Debug> Value for T {}
// Geometrically sized, write-once pages keep references stable while other
// file arenas intern more types. Indexed reads never lock the lookup map.
#[derive(Debug)]
pub struct TypePool<K: Key, T: Value, I: Index> {
    keys: RwLock<HashMap<K, I>>,
    pages: [OnceLock<Box<[OnceLock<T>]>>; 32],
}
impl<K: Key, T: Value, I: Index> PartialEq for TypePool<K, T, I> {
    fn eq(&self, other: &Self) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        // Avoid holding locks on two pools at once.
        let keys = self.keys.read().unwrap().clone();
        if keys != *other.keys.read().unwrap() {
            return false;
        }
        (0..keys.len()).all(|i| self.slot(i).get() == other.slot(i).get())
    }
}
impl<K: Key, T: Value, I: Index> Eq for TypePool<K, T, I> {}
impl<K: Key, T: Value, I: Index> Default for TypePool<K, T, I> {
    fn default() -> Self {
        Self {
            keys: Default::default(),
            pages: Default::default(),
        }
    }
}
impl<K: Key, T: Value, I: Index> TypePool<K, T, I> {
    pub fn lookup(&self, key: &K) -> Option<I> {
        self.keys.read().unwrap().get(key).copied()
    }
    pub fn get(&self, id: I) -> &T {
        assert_eq!(id.file_id(), FileId::TYPES);
        self.slot(id.raw()).get().expect("interned type")
    }
    pub fn checkpoint(&self) -> usize {
        self.keys.read().unwrap().len()
    }

    // A discarded worker round may have interned shapes referencing its
    // private signatures. Keep only the prefix visible before the fork.
    pub fn prefix(&self, len: usize) -> Arc<Self> {
        let mut pool = Self::default();
        for (shape, &id) in self.keys.read().unwrap().iter() {
            if id.raw() < len {
                pool.slot(id.raw())
                    .set(self.slot(id.raw()).get().unwrap().clone())
                    .unwrap();
                pool.keys.get_mut().unwrap().insert(shape.clone(), id);
            }
        }
        Arc::new(pool)
    }
    fn slot(&self, index: usize) -> &OnceLock<T> {
        let page = (index + 1).ilog2() as usize;
        let size = 1usize << page;
        &self.pages[page].get_or_init(|| (0..size).map(|_| OnceLock::new()).collect())
            [index + 1 - size]
    }
    pub fn intern(&self, key: K, ty: T) -> I {
        if let Some(&id) = self.keys.read().unwrap().get(&key) {
            return id;
        }
        // A competing worker may have published the same shape in the meantime.
        let mut keys = self.keys.write().unwrap();
        let next = keys.len();
        *keys.entry(key).or_insert_with(|| {
            self.slot(next).set(ty).expect("fresh type slot");
            I::new(FileId::TYPES, next)
        })
    }
}
