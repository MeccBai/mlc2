use mlc_core::FileId;
use std::{collections::HashMap, sync::Arc};

/// File-owned arena groups. Registration never replaces an existing file.
#[derive(Debug, Default)]
pub struct ArenaStore<T> {
    // During a batch, files contains only newly published or edited arenas.
    files: HashMap<FileId, T>,
    snapshot: Option<Arc<HashMap<FileId, T>>>,
}

impl<T> ArenaStore<T> {
    pub(crate) fn begin_batch(&mut self) {
        assert!(self.snapshot.is_none());
        self.snapshot = Some(Arc::new(std::mem::take(&mut self.files)));
    }

    pub(crate) fn fork(&self) -> Self {
        assert!(self.files.is_empty(), "fork must precede publication");
        Self {
            files: HashMap::new(),
            snapshot: Some(Arc::clone(self.snapshot.as_ref().expect("active batch"))),
        }
    }

    pub(crate) fn edits(&mut self) -> impl Iterator<Item = (FileId, &mut T)> {
        self.files.iter_mut().map(|(id, file)| (*id, file))
    }

    /// Drop snapshot references before committing shared worker deltas.
    /// Preserve all untouched files in the coordinator's original map.
    pub(crate) fn commit_into(mut self, dest: &mut Self, mut apply: impl FnMut(&mut T, T)) {
        let snapshot = self.snapshot.take().expect("active batch");
        drop(Arc::into_inner(snapshot).expect("worker views still live"));
        for (id, file) in self.files {
            use std::collections::hash_map::Entry;
            match dest.files.entry(id) {
                Entry::Occupied(mut old) => apply(old.get_mut(), file),
                Entry::Vacant(new) => {
                    new.insert(file);
                }
            }
        }
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        assert!(self.snapshot.is_none());
        self.files.values_mut()
    }
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
            snapshot: None,
        }
    }

    pub fn register(&mut self, id: FileId, value: T) -> Result<(), FileId> {
        if self
            .snapshot
            .as_ref()
            .is_some_and(|base| base.contains_key(&id))
        {
            return Err(id);
        }
        match self.files.entry(id) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(value);
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => Err(id),
        }
    }

    pub fn get(&self, id: FileId) -> Option<&T> {
        self.files
            .get(&id)
            .or_else(|| self.snapshot.as_ref()?.get(&id))
    }

    pub fn iter(&self) -> impl Iterator<Item = (FileId, &T)> {
        let inherited = self
            .snapshot
            .iter()
            .flat_map(|base| base.iter())
            .filter(|(id, _)| !self.files.contains_key(id));
        self.files
            .iter()
            .chain(inherited)
            .map(|(id, value)| (*id, value))
    }
    pub fn get_mut(&mut self, id: FileId) -> Option<&mut T>
    where
        T: Clone,
    {
        use std::collections::hash_map::Entry;
        let Some(base) = &self.snapshot else {
            return self.files.get_mut(&id);
        };
        Some(match self.files.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(base.get(&id)?.clone()),
        })
    }
    pub fn remove(&mut self, id: FileId) -> Option<T> {
        assert!(self.snapshot.is_none());
        self.files.remove(&id)
    }
}

use mlc_core::{CompilerTypes, Lookup, TargetLayout, TypeIndex};
impl<T: Lookup<CompilerTypes>> Lookup<CompilerTypes> for ArenaStore<T> {
    fn target_layout(&self) -> TargetLayout {
        self.iter()
            .find(|(id, _)| *id != FileId::TYPES)
            .map(|(_, file)| file.target_layout())
            .unwrap_or_default()
    }
    fn get_type(&self, index: TypeIndex) -> &mlc_core::CompileType<CompilerTypes> {
        self.get(index.file_id())
            .expect("registered type arena")
            .get_type(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mlc_core::{CompileType, arena::Index};

    struct File(CompileType<CompilerTypes>, usize);
    impl Lookup<CompilerTypes> for File {
        fn target_layout(&self) -> TargetLayout {
            TargetLayout {
                ptr_size: self.1,
                ptr_align: self.1,
            }
        }
        fn get_type(&self, index: TypeIndex) -> &CompileType<CompilerTypes> {
            assert_eq!(index.slot(), 0);
            &self.0
        }
    }

    #[test]
    fn worker_edits_are_sparse_and_isolated_from_publication() {
        let [a, b, c] = [0, 1, 2].map(FileId::from_target);
        let mut batch = ArenaStore::new();
        batch.register(a, 1).unwrap();
        batch.register(b, 2).unwrap();
        batch.begin_batch();
        let seed = batch.fork();
        let mut worker = seed.fork();
        assert!(std::ptr::eq(worker.get(a).unwrap(), batch.get(a).unwrap()));
        assert_eq!(worker.edits().count(), 0);
        *worker.get_mut(a).unwrap() = 3;
        *worker.get_mut(a).unwrap() += 1;
        assert_eq!(
            worker.edits().map(|(id, v)| (id, *v)).collect::<Vec<_>>(),
            [(a, 4)]
        );
        assert_eq!(worker.iter().count(), 2);
        assert_eq!(batch.get(a), Some(&1));
        assert_eq!(batch.register(b, 5), Err(b));
        *batch.get_mut(b).unwrap() = 6;
        batch.register(c, 7).unwrap();
        assert_eq!(worker.get(b), Some(&2));
        assert_eq!(worker.get(c), None);
        drop((worker, seed));
        let mut dest = ArenaStore::new();
        dest.register(a, 1).unwrap();
        dest.register(b, 2).unwrap();
        batch.commit_into(&mut dest, |old, new| {
            assert_eq!(*old, 2);
            *old = new;
        });
        assert_eq!(
            [a, b, c].map(|id| dest.get(id).copied().unwrap()),
            [1, 6, 7]
        );
    }

    #[test]
    fn equal_slots_route_by_file_and_reserved_types_do_not_set_layout() {
        let mut store = ArenaStore::new();
        let module = FileId::from_target(0);
        store
            .register(FileId::TYPES, File(CompileType::Str, 8))
            .unwrap();
        store
            .register(module, File(CompileType::TypePack(vec![]), 4))
            .unwrap();
        assert_eq!(store.target_layout().ptr_size, 4);
        assert_eq!(
            store.get_type(TypeIndex::new(FileId::TYPES, 0)),
            &CompileType::Str
        );
        assert_eq!(
            store.get_type(TypeIndex::new(module, 0)),
            &CompileType::TypePack(vec![])
        );
    }
}
