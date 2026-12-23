use mlc_core::FileId;
use std::collections::HashMap;

/// File-owned arena groups. Registration never replaces an existing file.
#[derive(Debug, Default)]
pub struct ArenaStore<T> {
    files: HashMap<FileId, T>,
}

impl<T> ArenaStore<T> {
    pub fn into_files(self) -> impl Iterator<Item = (FileId, T)> {
        self.files.into_iter()
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.files.values_mut()
    }
    pub fn new() -> Self {
        Self {
            files: HashMap::new(),
        }
    }

    pub fn register(&mut self, id: FileId, value: T) -> Result<(), FileId> {
        match self.files.entry(id) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(value);
                Ok(())
            }
            std::collections::hash_map::Entry::Occupied(_) => Err(id),
        }
    }

    pub fn get(&self, id: FileId) -> Option<&T> {
        self.files.get(&id)
    }

    pub fn iter(&self) -> impl Iterator<Item = (FileId, &T)> {
        self.files.iter().map(|(id, value)| (*id, value))
    }
    pub fn get_mut(&mut self, id: FileId) -> Option<&mut T> {
        self.files.get_mut(&id)
    }
    pub fn remove(&mut self, id: FileId) -> Option<T> {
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
