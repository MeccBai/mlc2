use crate::ast::{
    config::{self, FileId},
    function::{FuncSymbol, InterfaceSymbol},
    generic::GenericParameter,
    types::CompileType,
};
use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, OnceLock};

pub type Ident = String;
mod store;
pub use store::ArenaStore;

pub struct ArenaIndex<T> {
    file_id: FileId,
    index: usize,
    _marker: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for ArenaIndex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ArenaIndex({:?}, {})", self.file_id, self.index)
    }
}

impl<T> PartialEq for ArenaIndex<T> {
    fn eq(&self, other: &Self) -> bool {
        self.file_id == other.file_id && self.index == other.index
    }
}

impl<T> Eq for ArenaIndex<T> {}

impl<T> std::hash::Hash for ArenaIndex<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.index.hash(state);
        self.file_id.hash(state);
    }
}

impl<T> Copy for ArenaIndex<T> {}

impl<T> Clone for ArenaIndex<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> ArenaIndex<T> {
    // Both segments grow during declaration parsing. Tag the slot so freezing
    // never renumbers an index already referenced by a signature or EIR.
    const INSTANCE: usize = 1 << (usize::BITS - 1);
    fn slot(self) -> usize {
        self.index & !Self::INSTANCE
    }
    fn dynamic(self) -> bool {
        self.index & Self::INSTANCE != 0
    }

    fn new(file_id: FileId, index: usize) -> Self {
        Self {
            file_id,
            index,
            _marker: PhantomData,
        }
    }

    pub fn empty() -> Self {
        Self::new(FileId::new(usize::MAX), usize::MAX)
    }

    pub fn is_empty(self) -> bool {
        self.index == usize::MAX
    }

    pub fn file_id(self) -> FileId {
        self.file_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedArena<T> {
    pub layout: config::TargetLayout,
    file_id: FileId,
    declarations: Arc<Segment<T>>,
    instances: Arc<Segment<T>>,
    workers: Option<Arc<Delta<T>>>,
    holders: HashMap<ArenaIndex<T>, (String, T)>,
    frozen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment<T> {
    values: Vec<Option<T>>,
    names: HashMap<Ident, ArenaIndex<T>>,
}
impl<T> Default for Segment<T> {
    fn default() -> Self {
        Self {
            values: vec![],
            names: HashMap::new(),
        }
    }
}

// A failed construction can leave a hole. New slots always append so indices
// borrowed by another worker never change, even on retry.
#[derive(Debug)]
struct Delta<T> {
    state: Mutex<(usize, HashMap<Ident, ArenaIndex<T>>)>,
    pages: [OnceLock<Box<[OnceLock<(String, ArenaIndex<T>, T)>]>>; 32],
}
impl<T> PartialEq for Delta<T> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl<T> Eq for Delta<T> {}
impl<T> Delta<T> {
    fn slot(&self, index: usize) -> &OnceLock<(String, ArenaIndex<T>, T)> {
        let page = (index + 1).ilog2() as usize;
        let size = 1usize << page;
        &self.pages[page].get_or_init(|| (0..size).map(|_| OnceLock::new()).collect())
            [index + 1 - size]
    }
}

impl<T: Clone> NamedArena<T> {
    pub(crate) fn begin_workers(&mut self) {
        assert!(self.workers.is_none());
        self.workers = Some(Arc::new(Delta {
            state: Mutex::new((0, HashMap::new())),
            pages: Default::default(),
        }));
    }
    pub(crate) fn end_workers(&mut self) {
        let delta = Arc::into_inner(self.workers.take().unwrap()).expect("worker views still live");
        let (count, names) = delta.state.into_inner().unwrap();
        let instances = Arc::make_mut(&mut self.instances);
        let start = instances.values.len();
        instances.values.resize_with(start + count, || None);
        for page in delta.pages {
            if let Some(slots) = page.into_inner() {
                for slot in slots.into_vec() {
                    if let Some((_, id, value)) = slot.into_inner() {
                        instances.values[id.slot()] = Some(value);
                    }
                }
            }
        }
        instances.names.extend(names);
    }
    fn insert_holder(&mut self, name: String, value: T) -> ArenaIndex<T> {
        let Some(delta) = &self.workers else {
            return self.insert_instance(name, value);
        };
        let mut state = delta.state.lock().unwrap();
        let id = ArenaIndex::new(
            self.file_id,
            (self.instances.values.len() + state.0) | ArenaIndex::<T>::INSTANCE,
        );
        state.0 += 1;
        self.holders.insert(id, (name, value));
        id
    }
    fn alias(&mut self, name: String, id: ArenaIndex<T>) {
        if let Some(delta) = &self.workers {
            delta.state.lock().unwrap().1.insert(name, id);
        } else if self.frozen {
            if !self.declarations.names.contains_key(&name) {
                Arc::make_mut(&mut self.instances).names.insert(name, id);
            }
        } else {
            Arc::make_mut(&mut self.declarations).names.insert(name, id);
        }
    }
    pub fn file_id(&self) -> FileId {
        self.file_id
    }
    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }
    pub(crate) fn forget_name(&mut self, name: &str) {
        if let Some(delta) = &self.workers {
            self.holders.retain(|_, (key, _)| key != name);
            delta.state.lock().unwrap().1.remove(name);
        } else if Arc::make_mut(&mut self.instances)
            .names
            .remove(name)
            .is_none()
            && !self.frozen
        {
            Arc::make_mut(&mut self.declarations).names.remove(name);
        }
    }
    pub fn empty() -> Self {
        Self::for_file(FileId::new(1))
    }
    pub fn for_file(file_id: FileId) -> Self {
        Self {
            layout: Default::default(),
            file_id,
            declarations: Default::default(),
            instances: Default::default(),
            workers: None,
            holders: HashMap::new(),
            frozen: false,
        }
    }
    pub fn insert(&mut self, name: Ident, value: T) -> ArenaIndex<T> {
        assert!(!self.frozen, "cannot add a frozen declaration");
        self.allocate(name, value, false)
    }
    pub(crate) fn insert_instance(&mut self, name: Ident, value: T) -> ArenaIndex<T> {
        self.allocate(name, value, true)
    }
    fn allocate(&mut self, name: Ident, value: T, dynamic: bool) -> ArenaIndex<T> {
        if let Some(id) = self.lookup(&name) {
            return id;
        }
        if let Some(delta) = &self.workers {
            assert!(dynamic);
            let mut state = delta.state.lock().unwrap();
            if let Some(id) = state.1.get(&name) {
                return *id;
            }
            let slot = state.0;
            let id = ArenaIndex::new(
                self.file_id,
                (self.instances.values.len() + slot) | ArenaIndex::<T>::INSTANCE,
            );
            assert!(delta.slot(slot).set((name.clone(), id, value)).is_ok());
            state.0 += 1;
            state.1.insert(name, id);
            return id;
        }
        let (segment, tag) = if dynamic {
            (&mut self.instances, ArenaIndex::<T>::INSTANCE)
        } else {
            (&mut self.declarations, 0)
        };
        let id = ArenaIndex::new(self.file_id, segment.values.len() | tag);
        let segment = Arc::make_mut(segment);
        segment.values.push(Some(value));
        segment.names.insert(name, id);
        id
    }
    fn segment(&self, id: ArenaIndex<T>) -> &Segment<T> {
        if id.dynamic() {
            &self.instances
        } else {
            &self.declarations
        }
    }
    pub fn get(&self, index: ArenaIndex<T>) -> &T {
        assert_eq!(
            index.file_id, self.file_id,
            "index belongs to another file arena"
        );
        self.try_get(index).expect("published arena slot")
    }
    fn try_get(&self, index: ArenaIndex<T>) -> Option<&T> {
        if let Some(slot) = self.segment(index).values.get(index.slot()) {
            return slot.as_ref();
        }
        if !index.dynamic() || index.is_empty() {
            return None;
        }
        if let Some((_, value)) = self.holders.get(&index) {
            return Some(value);
        }
        let delta = self.workers.as_ref()?;
        let slot = index.slot() - self.instances.values.len();
        // Readers never allocate a page or take the allocation lock.
        let page = (slot + 1).ilog2() as usize;
        let entries = delta.pages.get(page)?.get()?;
        entries[slot + 1 - (1usize << page)]
            .get()
            .map(|(_, _, v)| v)
    }
    pub fn contains(&self, index: ArenaIndex<T>) -> bool {
        index.file_id == self.file_id && self.try_get(index).is_some()
    }
    pub fn get_mut(&mut self, index: ArenaIndex<T>) -> &mut T {
        assert_eq!(
            index.file_id, self.file_id,
            "index belongs to another file arena"
        );
        let segment = if index.dynamic() {
            &mut self.instances
        } else {
            assert!(!self.frozen, "cannot modify a frozen declaration");
            &mut self.declarations
        };
        assert!(self.workers.is_none(), "worker snapshots are immutable");
        Arc::make_mut(segment).values[index.slot()]
            .as_mut()
            .unwrap()
    }
    fn lookup(&self, name: &str) -> Option<ArenaIndex<T>> {
        self.declarations
            .names
            .get(name)
            .or_else(|| self.instances.names.get(name))
            .copied()
            .or_else(|| {
                self.holders
                    .iter()
                    .find_map(|(id, (key, _))| (key == name).then_some(*id))
            })
            .or_else(|| {
                self.workers
                    .as_ref()?
                    .state
                    .lock()
                    .unwrap()
                    .1
                    .get(name)
                    .copied()
            })
    }
    pub fn get_by_name(&self, name: &String) -> Option<ArenaIndex<T>> {
        self.lookup(name)
    }
    pub fn get_by_ident(&self, name: Ident) -> Option<ArenaIndex<T>> {
        self.lookup(&name)
    }
    pub fn value_by_ident(&self, name: Ident) -> Option<&T> {
        self.lookup(&name).map(|id| self.get(id))
    }
    pub fn set(&mut self, index: &ArenaIndex<T>, data: T) {
        if let Some(delta) = &self.workers {
            let (name, _) = self
                .holders
                .remove(index)
                .expect("worker-local type holder");
            let slot = index.slot() - self.instances.values.len();
            assert!(delta.slot(slot).set((name.clone(), *index, data)).is_ok());
            delta.state.lock().unwrap().1.insert(name, *index);
        } else {
            *self.get_mut(*index) = data;
        }
    }
    fn names(&self) -> impl Iterator<Item = (&String, &ArenaIndex<T>)> {
        let new = self.workers.iter().flat_map(|delta| {
            let state = delta.state.lock().unwrap();
            state
                .1
                .values()
                .filter_map(|id| {
                    if id.file_id() != self.file_id || !id.dynamic() {
                        return None;
                    }
                    let slot = id.slot() - self.instances.values.len();
                    delta.slot(slot).get().map(|(name, id, _)| (name, id))
                })
                .collect::<Vec<_>>()
        });
        self.declarations
            .names
            .iter()
            .chain(&self.instances.names)
            .chain(new)
    }
    pub fn entries(&self) -> impl Iterator<Item = (&String, ArenaIndex<T>, &T)> {
        self.names().map(|(name, id)| (name, *id, self.get(*id)))
    }
}

pub fn get_ident(name: &String) -> Ident {
    name.clone()
}

mod types;
pub use types::TypeArena;
pub type TypeIndex = ArenaIndex<CompileType>;

pub type GenericArena = NamedArena<GenericParameter>;
pub type GenericIndex = ArenaIndex<GenericParameter>;

pub type FuncArena = NamedArena<FuncSymbol>;
pub type FuncIndex = ArenaIndex<FuncSymbol>;

pub type InterfaceArena = NamedArena<InterfaceSymbol>;
pub type InterfaceIndex = ArenaIndex<InterfaceSymbol>;

impl FuncIndex {}

#[cfg(test)]
mod tests {
    use super::NamedArena;

    #[test]
    fn workers_share_indices_and_merge_only_published_slots() {
        let mut arena = NamedArena::empty();
        let original = arena.insert_instance("existing".into(), 77);
        arena.freeze();
        arena.begin_workers();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for i in 0..4 {
                let mut view = arena.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    let key = view.insert_instance("common".into(), i);
                    view.insert_instance(i.to_string(), i);
                    barrier.wait();
                    assert_eq!(view.get_by_ident("common".into()), Some(key));
                    assert_eq!(view.entries().count(), 6);
                });
            }
        });
        let mut worker = arena.clone();
        let failed = worker.insert_holder("temp".into(), -1);
        worker.forget_name("temp");
        let ready = worker.insert_holder("temp".into(), 0);
        assert_ne!(failed, ready);
        assert_eq!(worker.get(ready), &0);
        assert!(!arena.contains(ready));
        worker.set(&ready, 42);
        assert_eq!(arena.get(ready), &42);
        drop(worker);
        arena.end_workers();
        assert!(!arena.contains(failed));
        assert_eq!(arena.get(original), &77);
        assert_eq!(arena.get(ready), &42);
        assert_eq!(arena.entries().count(), 7);
    }

    #[test]
    fn interleaved_instances_keep_their_identity_across_freeze() {
        let mut arena = NamedArena::empty();
        let first = arena.insert("first".into(), 1);
        let early = arena.insert_instance("early".into(), 2);
        let last = arena.insert("last".into(), 3);
        arena.freeze();
        let late = arena.insert_instance("late".into(), 4);
        assert_eq!(arena.insert_instance("early".into(), 42), early);
        *arena.get_mut(early) = 5;
        assert_eq!(
            [first, early, last, late].map(|id| *arena.get(id)),
            [1, 5, 3, 4]
        );
        arena.forget_name("early");
        assert_eq!(arena.get_by_ident("early".into()), None);
        assert_eq!(arena.entries().count(), 3);
    }

    #[test]
    #[should_panic(expected = "cannot modify a frozen declaration")]
    fn frozen_declarations_cannot_be_replaced() {
        let mut arena = NamedArena::empty();
        let id = arena.insert("original".into(), 1);
        arena.freeze();
        arena.set(&id, 2);
    }
}
