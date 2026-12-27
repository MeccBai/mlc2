//! Frozen declarations and concurrent specialization storage.
use crate::{FileId, TargetLayout};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};
pub type Ident = String;
pub trait Index: Copy + Eq + std::hash::Hash + std::fmt::Debug {
    const INSTANCE: usize = 1 << (usize::BITS - 1);
    fn new(file: FileId, index: usize) -> Self;
    fn file_id(self) -> FileId;
    fn raw(self) -> usize;
    fn is_empty(self) -> bool {
        self.raw() == usize::MAX
    }
    fn slot(self) -> usize {
        self.raw() & !Self::INSTANCE
    }
    fn dynamic(self) -> bool {
        self.raw() & Self::INSTANCE != 0
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedArena<T, I: Index> {
    pub layout: TargetLayout,
    file_id: FileId,
    declarations: Arc<Segment<T, I>>,
    instances: Arc<Segment<T, I>>,
    workers: Option<Arc<OnceLock<Box<Delta<T, I>>>>>,
    holders: HashMap<I, (String, T)>,
    frozen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment<T, I: Index> {
    values: Vec<Option<T>>,
    names: HashMap<Ident, I>,
}
impl<T, I: Index> Default for Segment<T, I> {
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
struct Delta<T, I: Index> {
    state: Mutex<(usize, HashMap<Ident, I>)>,
    pages: [OnceLock<Box<[OnceLock<(String, I, T)>]>>; 32],
}
impl<T, I: Index> PartialEq for Delta<T, I> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
impl<T, I: Index> Eq for Delta<T, I> {}
impl<T, I: Index> Delta<T, I> {
    fn create() -> Box<Self> {
        Box::new(Self {
            state: Mutex::new((0, HashMap::new())),
            pages: Default::default(),
        })
    }

    fn slot(&self, index: usize) -> &OnceLock<(String, I, T)> {
        let page = (index + 1).ilog2() as usize;
        let size = 1usize << page;
        &self.pages[page].get_or_init(|| (0..size).map(|_| OnceLock::new()).collect())
            [index + 1 - size]
    }
}

impl<T: Clone, I: Index> NamedArena<T, I> {
    pub fn begin_workers(&mut self) {
        assert!(self.workers.is_none());
        self.workers = Some(Arc::default());
    }
    // Reads never allocate a delta. All clones share the first writer's pages.
    fn delta(&self) -> Option<&Delta<T, I>> {
        self.workers.as_ref()?.get().map(Box::as_ref)
    }
    pub fn has_worker_changes(&self) -> bool {
        self.delta().is_some()
    }
    pub fn end_workers(&mut self) {
        let cell = Arc::into_inner(self.workers.take().unwrap()).expect("worker views still live");
        let Some(delta) = cell.into_inner() else {
            return;
        };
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
    pub fn insert_holder(&mut self, name: String, value: T) -> I {
        let Some(delta) = &self.workers else {
            return self.insert_instance(name, value);
        };
        let delta = delta.get_or_init(Delta::create);
        let mut state = delta.state.lock().unwrap();
        let id = I::new(
            self.file_id,
            (self.instances.values.len() + state.0) | I::INSTANCE,
        );
        state.0 += 1;
        self.holders.insert(id, (name, value));
        id
    }
    pub fn alias(&mut self, name: String, id: I) {
        if let Some(delta) = &self.workers {
            delta
                .get_or_init(Delta::create)
                .state
                .lock()
                .unwrap()
                .1
                .insert(name, id);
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
    pub fn frozen(&self) -> bool {
        self.frozen
    }
    pub fn freeze(&mut self) {
        self.frozen = true;
    }
    pub fn forget_name(&mut self, name: &str) {
        if let Some(delta) = &self.workers {
            self.holders.retain(|_, (key, _)| key != name);
            if let Some(delta) = delta.get() {
                delta.state.lock().unwrap().1.remove(name);
            }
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
    pub fn insert(&mut self, name: Ident, value: T) -> I {
        assert!(!self.frozen, "cannot add a frozen declaration");
        self.allocate(name, value, false)
    }
    pub fn insert_instance(&mut self, name: Ident, value: T) -> I {
        self.allocate(name, value, true)
    }
    fn allocate(&mut self, name: Ident, value: T, dynamic: bool) -> I {
        if let Some(id) = self.lookup(&name) {
            return id;
        }
        if let Some(delta) = &self.workers {
            assert!(dynamic);
            let delta = delta.get_or_init(Delta::create);
            let mut state = delta.state.lock().unwrap();
            if let Some(id) = state.1.get(&name) {
                return *id;
            }
            let slot = state.0;
            let id = I::new(
                self.file_id,
                (self.instances.values.len() + slot) | I::INSTANCE,
            );
            assert!(delta.slot(slot).set((name.clone(), id, value)).is_ok());
            state.0 += 1;
            state.1.insert(name, id);
            return id;
        }
        let (segment, tag) = if dynamic {
            (&mut self.instances, I::INSTANCE)
        } else {
            (&mut self.declarations, 0)
        };
        let id = I::new(self.file_id, segment.values.len() | tag);
        let segment = Arc::make_mut(segment);
        segment.values.push(Some(value));
        segment.names.insert(name, id);
        id
    }
    fn segment(&self, id: I) -> &Segment<T, I> {
        if id.dynamic() {
            &self.instances
        } else {
            &self.declarations
        }
    }
    pub fn get(&self, index: I) -> &T {
        assert_eq!(
            index.file_id(),
            self.file_id,
            "index belongs to another file arena"
        );
        self.try_get(index).expect("published arena slot")
    }
    fn try_get(&self, index: I) -> Option<&T> {
        if let Some(slot) = self.segment(index).values.get(index.slot()) {
            return slot.as_ref();
        }
        if !index.dynamic() || index.is_empty() {
            return None;
        }
        if let Some((_, value)) = self.holders.get(&index) {
            return Some(value);
        }
        let delta = self.delta()?;
        let slot = index.slot() - self.instances.values.len();
        // Readers never allocate a page or take the allocation lock.
        let page = (slot + 1).ilog2() as usize;
        let entries = delta.pages.get(page)?.get()?;
        entries[slot + 1 - (1usize << page)]
            .get()
            .map(|(_, _, v)| v)
    }
    pub fn contains(&self, index: I) -> bool {
        index.file_id() == self.file_id && self.try_get(index).is_some()
    }
    pub fn get_mut(&mut self, index: I) -> &mut T {
        assert_eq!(
            index.file_id(),
            self.file_id,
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
    pub fn lookup(&self, name: &str) -> Option<I> {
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
            .or_else(|| self.delta()?.state.lock().unwrap().1.get(name).copied())
    }
    pub fn get_by_name(&self, name: &String) -> Option<I> {
        self.lookup(name)
    }
    pub fn get_by_ident(&self, name: Ident) -> Option<I> {
        self.lookup(&name)
    }
    pub fn value_by_ident(&self, name: Ident) -> Option<&T> {
        self.lookup(&name).map(|id| self.get(id))
    }
    pub fn set(&mut self, index: &I, data: T) {
        if let Some(delta) = &self.workers {
            let (name, _) = self
                .holders
                .remove(index)
                .expect("worker-local type holder");
            let slot = index.slot() - self.instances.values.len();
            let delta = delta.get().expect("allocated worker holder");
            assert!(delta.slot(slot).set((name.clone(), *index, data)).is_ok());
            delta.state.lock().unwrap().1.insert(name, *index);
        } else {
            *self.get_mut(*index) = data;
        }
    }
    pub fn names(&self) -> impl Iterator<Item = (&String, &I)> {
        let new = self.delta().into_iter().flat_map(|delta| {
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
    pub fn entries(&self) -> impl Iterator<Item = (&String, I, &T)> {
        self.names().map(|(name, id)| (name, *id, self.get(*id)))
    }
}

#[cfg(test)]
mod tests {
    use super::NamedArena;
    use crate::index::ArenaIndex;

    #[test]
    fn reads_and_duplicate_inserts_do_not_start_a_delta() {
        let mut arena = NamedArena::<_, ArenaIndex<()>>::empty();
        let id = arena.insert_instance("old".into(), 1);
        arena.freeze();
        arena.begin_workers();
        let mut worker = arena.clone();
        assert_eq!(worker.lookup("missing"), None);
        assert_eq!(worker.insert_instance("old".into(), 2), id);
        assert_eq!(worker.names().count(), 1);
        assert!(!arena.has_worker_changes());
        drop(worker);
        arena.end_workers();
        assert_eq!(arena.get(id), &1);
    }

    #[test]
    fn workers_share_indices_and_merge_only_published_slots() {
        let mut arena = NamedArena::<_, ArenaIndex<()>>::empty();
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
        let mut arena = NamedArena::<_, ArenaIndex<()>>::empty();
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
        let mut arena = NamedArena::<_, ArenaIndex<()>>::empty();
        let id = arena.insert("original".into(), 1);
        arena.freeze();
        arena.set(&id, 2);
    }
}
